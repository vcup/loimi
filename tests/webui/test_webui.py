"""Public WebUI seams: token generation, Make build/help, and API fixtures.

No browser internals are mocked. These checks protect the build artifact and the
wire shapes consumed by the CSR client; Rust unit tests cover their decoders.
"""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
TOKENS = ROOT / "webui/design-tokens.json"
GENERATOR = ROOT / "webui/build_tokens.py"
CSS = ROOT / "webui/design-tokens.css"
INDEX = ROOT / "webui/index.html"

import report  # noqa: E402  (sibling module in tests/webui)


def load_generator():
    spec = importlib.util.spec_from_file_location("webui_tokens", GENERATOR)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TokenContractTest(unittest.TestCase):
    def test_generated_css_is_deterministic_and_tracks_json(self):
        module = load_generator()
        first = module.generate(TOKENS.read_text())
        self.assertEqual(first, module.generate(TOKENS.read_text()))
        self.assertIn("light-dark(#F5F7FA, #141619)", first)
        self.assertIn("--semantic-color-surface-card: light-dark(#FFFFFF, #1D2024)", first)
        self.assertEqual(CSS.read_text(), first)

    def test_token_constraints(self):
        module = load_generator()
        document = json.loads(TOKENS.read_text())
        module.validate(document)
        self.assertEqual(document["loimi"]["constraints"]["typography"]["allowedFontSizesPx"],
                         [24, 15, 13, 12, 22])

    def test_component_css_uses_only_token_colors_and_allowed_font_sizes(self):
        css = (ROOT / "webui/style.css").read_text()
        self.assertNotRegex(css, r"#[0-9a-fA-F]{3,8}\b")
        sizes = {int(value) for value in re.findall(r"font-size:\s*(\d+)px", css)}
        self.assertLessEqual(sizes, {24, 15, 13, 12, 22})
        self.assertIn("prefers-reduced-motion", css)
        self.assertIn("@media (max-width: 1023px)", css)
        self.assertIn(".svg-focus", css)


class PublicBuildTest(unittest.TestCase):
    def test_help_lists_build_test_and_browser_checks(self):
        result = subprocess.run(["make", "webui-help"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        for target in ("webui-build", "webui-test", "webui-fmt", "webui-clippy",
                       "webui-browser-test"):
            self.assertIn(target, result.stdout)

    def test_clippy_gate_covers_the_host_workspace_and_the_wasm_target(self):
        """The host and wasm builds compile disjoint code; one gate must run both."""
        recipe = subprocess.run(["make", "-n", "webui-clippy"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", recipe.stdout)
        self.assertIn("clippy --locked -p loimi-webui --target wasm32-unknown-unknown -- -D warnings",
                      recipe.stdout)

    def test_fmt_gate_checks_the_whole_workspace(self):
        recipe = subprocess.run(["make", "-n", "webui-fmt"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("fmt --all -- --check", recipe.stdout)

    def test_webui_verify_runs_fmt_clippy_and_both_test_layers(self):
        recipe = subprocess.run(["make", "-n", "webui-verify"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("fmt --all -- --check", recipe.stdout)
        self.assertIn("clippy --locked -p loimi-webui --target wasm32-unknown-unknown", recipe.stdout)
        self.assertIn("unittest discover -s tests/webui", recipe.stdout)
        self.assertIn("tests/webui/browser_test.py", recipe.stdout)

    def test_make_build_invokes_trunk_and_tokens(self):
        result = subprocess.run(["make", "-n", "webui-build"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("build_tokens.py", result.stdout)
        self.assertIn("trunk build", result.stdout)
        self.assertIn("wasm32-unknown-unknown", result.stdout)

    def test_cargo_workspace_contains_csr_crate(self):
        manifest = json.loads(subprocess.check_output(
            ["/usr/bin/cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
            cwd=ROOT, text=True))
        names = {package["name"] for package in manifest["packages"]}
        self.assertIn("loimi-webui", names)


class SingleMainTest(unittest.TestCase):
    def test_index_html_does_not_ship_a_second_static_main(self):
        # The CSR app mounts its own <main id="main">; a static one in the shell
        # would leave two main landmarks and an empty one before hydration.
        html = INDEX.read_text()
        self.assertNotIn("<main", html)
        self.assertIn("<body", html)


class StorageSlotTest(unittest.TestCase):
    """The probe slot's length is load-bearing, so fixture and source must agree.

    `sessionStorage` charges an entry its name and its value. The health probe asks
    "can you take a value this long?" by writing to its own slot, and the page reads
    the answer as an answer about the lock. That inference holds only while the two
    slot names are the same length; a shorter probe name is cheaper than the write
    it stands for, so a store with exactly that much room left answers Ready and
    then refuses the lock an unaccounted submit needs. The browser fixture models a
    store that charges names, so these constants decide whether the gate can see the
    difference at all — hence one test that pins both sides to each other.
    """

    SOURCE = ROOT / "webui/src/write.rs"
    # Mirrors browser_test.py, which cannot import this module's Rust constants.
    FIXTURE_PROBE_SLOT = "loimi.storage-canary"
    FIXTURE_LOCK_SLOT = "loimi.unresolved_key"

    def source_constant(self, name):
        match = re.search(rf'pub const {name}: &str = "([^"]+)";', self.SOURCE.read_text())
        self.assertIsNotNone(match, f"{name} must be a plain string constant in webui/src/write.rs")
        return match.group(1)

    def test_probe_and_lock_slots_cost_the_same(self):
        probe = self.source_constant("STORAGE_PROBE_SLOT")
        lock = self.source_constant("UNRESOLVED_KEY_SLOT")
        self.assertEqual(len(probe), len(lock), "a cheaper probe slot measures the wrong store")
        self.assertEqual(len(probe), 20)
        self.assertNotEqual(probe, lock, "the probe must not write, or clean up, the lock's slot")
        self.assertEqual(lock, "loimi.unresolved_key", "the stored lock's name is a restore contract")

    def test_browser_fixture_binds_the_same_slots(self):
        # A fixture that named a different slot would model a store the page never
        # uses, and its `partial` mode would pass whether or not the page is right.
        self.assertEqual(self.FIXTURE_PROBE_SLOT, self.source_constant("STORAGE_PROBE_SLOT"))
        self.assertEqual(self.FIXTURE_LOCK_SLOT, self.source_constant("UNRESOLVED_KEY_SLOT"))


class ReportContractTest(unittest.TestCase):
    """The browser report must bind a run to its time, toolchain and bundle."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        (self.dist / "index.html").write_text("<!doctype html>")
        (self.dist / "app.js").write_text("console.log(1)")
        (self.dist / "app_bg.wasm").write_bytes(b"\x00asm")
        (self.dist / ".trunk-lock").write_text("ignored")
        self.shot = self.root / "shot.png"
        self.shot.write_bytes(b"\x89PNG")

    def build(self, **overrides):
        fields = {
            "run_id": "20261209T013000Z-1a2b3c4d",
            "started_at": "2026-12-09T01:30:00+00:00",
            "finished_at": "2026-12-09T01:32:10+00:00",
            "browser": {"name": "firefox", "version": "164.0a1", "binary": "/opt/firefox-nightly/firefox",
                        "driver": "/usr/bin/geckodriver"},
            "selenium_version": "4.54.0",
            "dist": self.dist,
            "checks": ["unauthenticated route shows credential gate"],
            "screenshots": [self.shot],
        }
        fields.update(overrides)
        return report.build_report(root=self.root, **fields)

    def test_fresh_report_validates_and_binds_the_current_bundle(self):
        evidence = self.build()
        self.assertEqual(report.validate_report(evidence, self.dist, self.root), [])
        self.assertEqual(evidence["dist"], report.dist_binding(self.dist))
        self.assertNotIn(".trunk-lock", evidence["dist"]["files"])
        self.assertEqual(evidence["screenshots"], ["shot.png"])

    def test_report_rejects_a_bundle_that_changed_after_the_run(self):
        evidence = self.build()
        (self.dist / "app.js").write_text("console.log(2)")
        problems = report.validate_report(evidence, self.dist, self.root)
        self.assertTrue(any("dist" in problem for problem in problems), problems)

    def test_report_requires_run_identity_and_toolchain_versions(self):
        for field, value in (("run_id", ""), ("run_id", "run-1"),
                             ("selenium_version", ""),
                             ("started_at", ""), ("finished_at", "not-a-time")):
            evidence = self.build(**{field: value})
            problems = report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(problems, f"{field}={value!r} must be rejected")
        evidence = self.build(browser={"name": "firefox", "version": "", "binary": "/opt/firefox-nightly/firefox"})
        self.assertTrue(report.validate_report(evidence, self.dist, self.root))

    def test_report_rejects_missing_screenshots_and_unordered_time(self):
        self.shot.unlink()
        self.assertTrue(report.validate_report(self.build(), self.dist, self.root))
        evidence = self.build(started_at="2026-12-09T01:32:10+00:00", finished_at="2026-12-09T01:30:00+00:00")
        self.assertTrue(report.validate_report(evidence, self.dist, self.root))

    def test_report_accepts_the_driven_browser_and_rejects_others(self):
        for name in ("firefox", "chrome"):
            evidence = self.build(browser={"name": name, "version": "157.0.8103.78",
                                           "binary": f"/usr/bin/{name}", "driver": f"/usr/bin/{name}driver"})
            self.assertEqual(report.validate_report(evidence, self.dist, self.root), [], name)
        for name in ("safari", "", None):
            evidence = self.build(browser={"name": name, "version": "1.0", "binary": "/usr/bin/other",
                                           "driver": "/usr/bin/otherdriver"})
            self.assertTrue(report.validate_report(evidence, self.dist, self.root), name)

    def test_report_requires_the_driver_that_ran_the_browser(self):
        for driver in ("", None):
            evidence = self.build(browser={"name": "chrome", "version": "157.0.8103.78",
                                           "binary": "/usr/bin/chrome", "driver": driver})
            problems = report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(any("driver" in problem for problem in problems), problems)

    def test_failed_run_never_leaves_a_valid_report(self):
        failure = report.build_failure_report(
            root=self.root, run_id="20261209T013000Z-1a2b3c4d",
            started_at="2026-12-09T01:30:00+00:00", finished_at="2026-12-09T01:31:00+00:00",
            browser={"name": "chrome", "version": "157.0.8103.78", "binary": "/usr/bin/chrome",
                     "driver": "/usr/bin/chromedriver"},
            selenium_version="4.54.0", dist=self.dist, checks=["partial"], screenshots=[self.shot],
            error="AssertionError: overview never rendered")
        self.assertEqual(failure["status"], "failed")
        self.assertIn("overview never rendered", failure["error"])
        problems = report.validate_report(failure, self.dist, self.root)
        self.assertTrue(any("failed" in problem for problem in problems), problems)

    def test_report_requires_recorded_checks(self):
        self.assertTrue(report.validate_report(self.build(checks=[]), self.dist, self.root))

    def test_dist_binding_is_content_addressed(self):
        first = report.dist_binding(self.dist)
        (self.dist / "app.js").write_text("console.log(1)")
        self.assertEqual(first, report.dist_binding(self.dist))
        (self.dist / "app.js").write_text("console.log(3)")
        self.assertNotEqual(first["sha256"], report.dist_binding(self.dist)["sha256"])


if __name__ == "__main__":
    unittest.main()
