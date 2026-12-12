"""The initramfs manifest source set must cover every compiled/run input.

M-A regression guard: the builder used a non-recursive `glob("*.rs")`, so nested
modules (e.g. `crates/loimi-core/src/network_config/linux.rs`) were absent from
the gateway manifest and an edit there could not surface as source drift. These
tests pin both directions: the builder must *collect* the recursive set, and the
evidence gate must *reject* a manifest whose source set omits any of it.
"""
import contextlib
import hashlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "product_vm_evidence_check", ROOT / "tests/product_vm/product_vm_evidence_check.py")
evidence_check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(evidence_check)


def sha256(content):
    return hashlib.sha256(content).hexdigest()


def load_builder():
    spec = importlib.util.spec_from_file_location(
        "product_build_initramfs", ROOT / "harness/product/build_initramfs.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# The independent compile-source derivation this file checks against. It is
# written out by hand (not imported from the builder) so a regression in the
# builder cannot silently redefine what "compiled" means.
def compiled_inputs(root):
    crates = root / "crates"
    return sorted(str(path.relative_to(root)) for path in
                  [root / "Cargo.toml", root / "Cargo.lock",
                   *crates.glob("*/Cargo.toml"), *crates.glob("*/src/**/*.rs")]
                  if path.is_file())


def scene_inputs(root):
    relative = [
        "Cargo.toml", "Cargo.lock",
        "Makefile", "mk/common.mk", "mk/product-vm.mk",
        "harness/vm/build_initramfs.py", "harness/vm/init.c",
        "harness/product/build_initramfs.py", "harness/product/constants.py",
        "harness/product/init.sh", "harness/product/poweroff.c",
        "harness/product/orchestrator.py",
    ]
    relative += [str(path.relative_to(root)) for path in
                 sorted((root / "harness/product/roles").iterdir())
                 if path.is_file() and path.suffix in (".py", ".sh")]
    return sorted(relative)


def build_worktree(root):
    """Materialize a miniature worktree with every required source present."""
    files = ["Cargo.toml", "Cargo.lock", "Makefile", "mk/common.mk",
             "mk/product-vm.mk", "harness/vm/build_initramfs.py",
             "harness/vm/init.c", "harness/product/build_initramfs.py",
             "harness/product/constants.py", "harness/product/init.sh",
             "harness/product/poweroff.c", "harness/product/orchestrator.py",
             "crates/loimi-core/Cargo.toml", "crates/loimi-core/src/lib.rs",
             "crates/loimi-core/src/network_config.rs",
             "crates/loimi-core/src/network_config/linux.rs",
             "crates/loimi-core/tests/network_config.rs",
             "crates/loimi/Cargo.toml", "crates/loimi/src/lib.rs",
             "crates/loimi/src/main.rs",
             "harness/product/roles/gateway.sh", "harness/product/roles/client.sh",
             "harness/product/roles/upstream.sh",
             "harness/product/roles/client_checks.py"]
    for relative in files:
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(f"// {relative}\n".encode())
    return files


class BuilderSourceCollectionTests(unittest.TestCase):
    """The builder must bind the recursive crate set, not a shallow glob."""

    def setUp(self):
        self.builder = load_builder()

    def test_gateway_sources_include_every_compiled_crate_input(self):
        manifest_keys = {str(path.relative_to(ROOT)) for path in
                         self.builder.collect_sources("gateway")}
        missing = sorted(set(compiled_inputs(ROOT)) - manifest_keys)
        self.assertEqual(missing, [],
                         "compiled crate sources missing from gateway manifest")

    def test_gateway_sources_include_nested_module(self):
        keys = {str(path.relative_to(ROOT)) for path in
                self.builder.collect_sources("gateway")}
        self.assertIn("crates/loimi-core/src/network_config/linux.rs", keys)
        self.assertIn("crates/loimi-core/src/network_config.rs", keys)

    def test_gateway_sources_include_live_runtime_scene_inputs(self):
        keys = {str(path.relative_to(ROOT)) for path in
                self.builder.collect_sources("gateway")}
        self.assertIn("harness/product/orchestrator.py", keys)
        self.assertIn("harness/product/constants.py", keys)
        self.assertIn("harness/product/roles/client_checks.py", keys)
        self.assertEqual(sorted(set(scene_inputs(ROOT)) - keys), [])

    def test_crate_sources_exclude_test_and_dev_only_files(self):
        keys = {str(path.relative_to(ROOT)) for path in self.builder.crate_sources()}
        self.assertNotIn("crates/loimi-core/tests/network_config.rs", keys)

    def test_guest_roles_do_not_claim_the_gateway_binary_sources(self):
        # client/upstream initramfs never embed the loimi binary, so binding Rust
        # sources there would be false evidence about what those images run.
        for role in ("client", "upstream"):
            with self.subTest(role=role):
                keys = {str(path.relative_to(ROOT)) for path in
                        self.builder.collect_sources(role)}
                self.assertFalse([key for key in keys if key.startswith("crates/")])
                self.assertIn("harness/product/orchestrator.py", keys)
                self.assertIn("harness/product/build_initramfs.py", keys)

    def test_unknown_role_is_rejected(self):
        with self.assertRaises(ValueError):
            self.builder.collect_sources("observer")

    def test_missing_source_fails_instead_of_hash_error(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        (root / "harness/product/roles").mkdir(parents=True)
        (root / "harness/product/constants.py").write_text("x\n", encoding="utf-8")
        with mock.patch.object(self.builder, "ROOT", root), \
                mock.patch.object(self.builder, "HARNESS", root / "harness/product"):
            with self.assertRaises(SystemExit):
                self.builder.collect_sources("client")


class ManifestSourceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        build_worktree(self.root)
        self.env = {}
        self.manifests = {}
        self.digests = {}
        for role in ("gateway", "client", "upstream"):
            image = self.root / f"{role}.img"
            image.write_bytes(role.encode())
            values = compiled_inputs(self.root) if role == "gateway" else []
            values = sorted(set(values) | set(scene_inputs(self.root)))
            self.digests[role] = {relative: sha256((self.root / relative).read_bytes())
                                  for relative in values}
            manifest = Path(str(image) + ".manifest.json")
            value = {"role": role, "sources": dict(self.digests[role])}
            manifest.write_text(json.dumps(value), encoding="utf-8")
            self.env[f"PRODUCT_VM_INITRAMFS_{role.upper()}"] = str(image)
            self.manifests[role] = (manifest, value)

    def write(self, role):
        manifest, value = self.manifests[role]
        manifest.write_text(json.dumps(value), encoding="utf-8")

    def validate(self):
        with mock.patch.object(evidence_check, "ROOT", self.root), \
                mock.patch.dict("os.environ", self.env, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            return evidence_check.validate_manifest_sources()

    def failure_reason(self):
        stream = io.StringIO()
        with mock.patch.object(evidence_check, "ROOT", self.root), \
                mock.patch.dict("os.environ", self.env, clear=True), \
                contextlib.redirect_stdout(stream):
            with self.assertRaises(SystemExit) as raised:
                evidence_check.validate_manifest_sources()
        self.assertEqual(raised.exception.code, 1)
        return json.loads(stream.getvalue())["reason"]

    def test_accepts_matching_sources_in_all_three_manifests(self):
        expected = sum(len(sources) for sources in self.digests.values())
        self.assertEqual(self.validate(), expected)

    def test_rejects_source_drift_in_each_role_manifest(self):
        for role in ("gateway", "client", "upstream"):
            with self.subTest(role=role):
                manifest, value = self.manifests[role]
                target = "harness/product/constants.py"
                value["sources"][target] = sha256(b"stale")
                self.write(role)
                self.assertIn("source drift",
                              self.failure_reason())
                value["sources"][target] = self.digests[role][target]
                self.write(role)

    def test_rejects_source_removed_from_worktree(self):
        (self.root / "harness/product/constants.py").unlink()
        self.assertIn("missing", self.failure_reason())

    def test_rejects_missing_empty_or_malformed_sources(self):
        variants = (None, {}, [], {"../outside": sha256(b"x")})
        for sources in variants:
            with self.subTest(sources=sources):
                manifest, value = self.manifests["client"]
                if sources is None:
                    value.pop("sources")
                else:
                    value["sources"] = sources
                self.write("client")
                self.assertIn("source", self.failure_reason())

    def test_rejects_gateway_manifest_that_omits_a_nested_module(self):
        # The M-A failure mode: a shallow collection silently skipped nested
        # modules, so "zero drift" was computed over an incomplete set.
        manifest, value = self.manifests["gateway"]
        del value["sources"]["crates/loimi-core/src/network_config/linux.rs"]
        self.write("gateway")
        reason = self.failure_reason()
        self.assertIn("incomplete", reason)
        self.assertIn("crates/loimi-core/src/network_config/linux.rs", reason)

    def test_rejects_gateway_manifest_that_omits_every_crate_source(self):
        manifest, value = self.manifests["gateway"]
        value["sources"] = {relative: digest for relative, digest in value["sources"].items()
                            if not relative.startswith("crates/")}
        self.write("gateway")
        self.assertIn("incomplete", self.failure_reason())

    def test_rejects_manifest_that_omits_the_orchestrator(self):
        for role in ("gateway", "client", "upstream"):
            with self.subTest(role=role):
                manifest, value = self.manifests[role]
                del value["sources"]["harness/product/orchestrator.py"]
                self.write(role)
                reason = self.failure_reason()
                self.assertIn("harness/product/orchestrator.py", reason)
                value["sources"] = dict(self.digests[role])
                self.write(role)

    def test_rejects_manifest_that_omits_a_role_script(self):
        manifest, value = self.manifests["client"]
        del value["sources"]["harness/product/roles/client_checks.py"]
        self.write("client")
        self.assertIn("incomplete", self.failure_reason())

    def test_completeness_check_does_not_excuse_extra_platform_sources(self):
        # Extra entries are allowed (e.g. mk/* edited without a rebuild) as long
        # as they hash clean; only omissions are fatal.
        manifest, value = self.manifests["client"]
        extra = self.root / "docs/note.md"
        extra.parent.mkdir(parents=True, exist_ok=True)
        extra.write_text("note\n", encoding="utf-8")
        value["sources"]["docs/note.md"] = sha256(extra.read_bytes())
        self.write("client")
        self.validate()

    def bound_environment(self):
        """A binding whose profile matches the interpreting process.

        The gate refuses a binding whose NAT profile differs from its own before
        it looks at sources, so a fixture that hardcoded one profile (the escape
        hatch's `nft` digest, say) would fail the default profile for the wrong
        reason and hide what this test is actually checking.
        """
        binary = self.root / evidence_check.constants.GATEWAY_BINARY
        binary.parent.mkdir(parents=True, exist_ok=True)
        binary.write_bytes(b"gateway")
        gateway_image = {} if not evidence_check.constants.REQUIRES_NFT else {
            "nft": {"sha256": "deadbeef"}}
        return {
            "run_id": "run-1",
            "source_revision": {"commit": "abc"},
            "lan_plan": {
                "nat_backend": evidence_check.constants.NAT_BACKEND,
                "masquerade": evidence_check.constants.MASQUERADE,
            },
            "artifacts": {
                "gateway_binary": {"path": str(binary)},
                # The escape hatch's image must bind `nft` (the LAN slice cannot
                # own its table without it); the default profile must bind none.
                "initramfs": {"gateway": dict(gateway_image)},
            },
        }

    def test_expected_environment_checks_sources_after_artifact_binding(self):
        bound = self.bound_environment()
        binary = Path(bound["artifacts"]["gateway_binary"]["path"])
        self.env.update(
            PRODUCT_VM_PREFIX="loimi-product",
            PRODUCT_VM_KERNEL=str(self.root / "kernel"),
            PRODUCT_VM_GATEWAY_BINARY=str(binary),
            PRODUCT_VM_RUN_ID="run-1",
            PRODUCT_VM_SOURCE_REVISION="abc",
        )
        with mock.patch.object(evidence_check, "ROOT", self.root), \
                mock.patch.dict("os.environ", self.env, clear=True), \
                mock.patch.object(evidence_check.orchestrator, "environment_binding",
                                  return_value=bound), \
                mock.patch.object(evidence_check, "validate_manifest_sources",
                                  return_value=3) as validate:
            self.assertEqual(evidence_check.expected_environment(), bound)
        validate.assert_called_once_with()


class MakeWiringTests(unittest.TestCase):
    """The cheap manifest gate must run before the expensive KVM round-trip."""

    def setUp(self):
        self.makefile = (ROOT / "mk/product-vm.mk").read_text(encoding="utf-8")

    def test_product_vm_run_depends_on_the_source_gate(self):
        self.assertIn("product-vm-run: product-vm-initramfs product-vm-sources",
                      self.makefile)

    def test_source_gate_target_runs_the_spine_checker(self):
        self.assertIn("tests/product_vm/manifest_source_check.py", self.makefile)
        self.assertIn("product-vm-sources", self.makefile.split(".PHONY:", 1)[1])

    def test_source_gate_is_documented_in_help(self):
        self.assertIn("make product-vm-sources", self.makefile)

    def test_test_suite_never_invokes_the_source_gate_via_make(self):
        # product-vm-test must stay hypervisor-free; the gate is a separate target.
        self.assertIn("product-vm-test:\n\t@$(PYTHON) -m unittest discover",
                      self.makefile)

    def test_default_nat_profile_is_none_and_selects_no_feature(self):
        """The released profile must be the default of the make entry.

        `PRODUCT_NAT_BACKEND ?= none` plus an empty `PRODUCT_FEATURES` is what
        makes `make product-vm-verify` prove the shipped configuration; a default
        that quietly required `--features nat-netfilter` would prove the escape
        hatch under the default's name.
        """
        self.assertIn("PRODUCT_NAT_BACKEND ?= none", self.makefile)
        none_branch = self.makefile.split("ifeq ($(PRODUCT_NAT_BACKEND),none)", 1)[1]
        self.assertIn("PRODUCT_FEATURES ?=", none_branch.split("else", 1)[0])
        # The empty assignment must not carry the feature.
        self.assertNotIn("nat-netfilter", none_branch.split("else", 1)[0])

    def test_netfilter_profile_selects_the_escape_hatch_feature(self):
        self.assertIn("else ifeq ($(PRODUCT_NAT_BACKEND),netfilter)", self.makefile)
        branch = self.makefile.split("else ifeq ($(PRODUCT_NAT_BACKEND),netfilter)", 1)[1]
        self.assertIn("PRODUCT_FEATURES ?= --features nat-netfilter",
                      branch.split("else", 1)[0])

    def test_unknown_nat_profile_is_refused_at_make_time(self):
        self.assertIn("$(error PRODUCT_NAT_BACKEND must be none or netfilter", self.makefile)
        result = subprocess.run(
            ["make", "-n", "product-build", "PRODUCT_NAT_BACKEND=ebpf"],
            cwd=ROOT, capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("PRODUCT_NAT_BACKEND must be none or netfilter", result.stderr)

    def test_profile_reaches_the_build_images_and_run_by_export(self):
        # One exported variable keeps the build, the images, the orchestrator and
        # the evidence gate on the same profile; a per-target variable would let
        # them disagree silently.
        self.assertIn("export PRODUCT_NAT_BACKEND", self.makefile)
        self.assertIn("$(PRODUCT_FEATURES)", self.makefile)

    def test_run_paths_do_not_collide_between_profiles(self):
        """Two profiles must not share a state dir, a serial dir or an image name.

        A `netfilter` run and a `none` run at the same run-id would otherwise
        overwrite each other's evidence, and the gate would read a summary
        recorded for the other profile.
        """
        for variable in ("PRODUCT_VM_GATEWAY_INITRAMFS", "PRODUCT_VM_CLIENT_INITRAMFS",
                         "PRODUCT_VM_UPSTREAM_INITRAMFS", "PRODUCT_VM_STATE_DIR",
                         "PRODUCT_VM_SERIAL_DIR"):
            line = next(line for line in self.makefile.splitlines()
                        if line.startswith(f"{variable} ?="))
            self.assertIn("$(PRODUCT_NAT_BACKEND)", line, line)

    def test_the_gateway_binary_is_profile_scoped(self):
        """Both profiles build the same package, so the binary needs its own path.

        Measured: the default-profile evidence of `v030-release11` was invalidated
        when the escape hatch was rebuilt, because cargo writes both builds to
        `target/release/loimi` and the gate then bound the *other* profile's
        binary. A per-profile copy makes each run's binary an artifact of record.
        """
        self.assertIn("PRODUCT_VM_GATEWAY_BINARY ?= target/product-vm/$(PRODUCT_NAT_BACKEND)/loimi",
                      self.makefile)
        # `product-build` must publish the fresh build to that path, or the
        # builder would embed a stale binary after every rebuild.
        build = self.makefile.split("product-build:\n", 1)[1].split("product-vm-initramfs:", 1)[0]
        self.assertIn("cp target/release/loimi", build)
        self.assertIn("$(PRODUCT_VM_GATEWAY_BINARY)", build)

    def test_builder_and_orchestrator_bind_the_profile_binary(self):
        for relative in ("harness/product/build_initramfs.py",
                         "harness/product/orchestrator.py"):
            with self.subTest(file=relative):
                source = (ROOT / relative).read_text(encoding="utf-8")
                self.assertIn("GATEWAY_BINARY", source)
                # The mutable cargo output must not be bound directly: it is
                # shared by both profiles.
                self.assertNotIn('ROOT / "target/release/loimi"', source)

    def test_spine_checker_is_not_discovered_as_a_unit_test(self):
        # A `test_*.py` name would make product-vm-test shell out to the gate and
        # blur "unit tests passed" with "manifests bind the right sources".
        self.assertFalse((ROOT / "tests/product_vm/test_manifest_source_check.py").exists())
        self.assertTrue((ROOT / "tests/product_vm/manifest_source_check.py").is_file())


class ManifestGateEntrypointTests(unittest.TestCase):
    """The make entry point must report failures as data, not tracebacks."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.checker = ROOT / "tests/product_vm/manifest_source_check.py"

    def run_checker(self, **paths):
        argv = [sys.executable, str(self.checker)]
        for role in ("gateway", "client", "upstream"):
            argv += [f"--{role}", str(paths[role])]
        return subprocess.run(argv, capture_output=True, text=True, check=False)

    def test_missing_manifests_fail_with_a_json_reason_not_a_traceback(self):
        images = {}
        for role in ("gateway", "client", "upstream"):
            image = self.root / f"{role}.img"
            image.write_bytes(b"placeholder")
            images[role] = image
        result = self.run_checker(**images)
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot read", result.stdout)
        self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
