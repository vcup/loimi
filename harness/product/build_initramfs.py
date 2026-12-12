#!/usr/bin/env python3
"""Build a role-specific initramfs for the v0.2.0 dual-NIC multi-VM product scene.

Layers on harness/vm/build_initramfs.py (the generic rootfs) and adds:
  - a static /init compiled from harness/product/poweroff.c (role dispatch via
    the kernel command line `loimi.role=...`);
  - /roles/* (role scripts + fixtures), baked from harness/product/roles;
  - per-role extras: the gateway gets the `loimi` binary and its dynamic libs
    plus a /roles/loimi.toml; all guests get /usr/bin/ip, /usr/bin/ping,
    /usr/bin/insmod, /usr/bin/modprobe and the e1000 NIC module;
  - the serial marker contract in <output>.manifest.json.
"""
import argparse
import datetime
import hashlib
import importlib.util
import ipaddress
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VM_BUILDER = ROOT / "harness/vm/build_initramfs.py"
HARNESS = ROOT / "harness/product"


def load_vm_builder():
    spec = importlib.util.spec_from_file_location("loimi_vm_initramfs", VM_BUILDER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def module_root():
    """Kernel module tree of the *running* kernel (the guest boots the same one)."""
    return Path(f"/usr/lib/modules/{os.uname().release}/kernel")


def required_module_files():
    """Resolve every module in `constants.NETFILTER_MODULES` to exactly one file.

    Fail-closed by construction: a name that matches zero files, or more than
    one, is a build failure. Returning a partial mapping (the old behaviour for
    a `len(matches) != 1` case was to abort, but the *caller* iterated a list
    that could silently be shorter if the constant and the tree disagreed)
    would let an image claim it runs the LAN slice while missing a module the
    slice needs.

    The set is profile-dependent: the default `none` profile has no NAT
    implementation, so its gateway image must bake **no** netfilter module and
    must still start the LAN slice. An empty request therefore returns an empty
    mapping instead of failing — baking the escape hatch's modules into a
    forwarding image would claim a capability that build does not contain.
    """
    sys.path.insert(0, str(HARNESS))
    import constants as scene  # noqa: E402
    root = module_root()
    resolved = {}
    for name in scene.NETFILTER_MODULES:
        matches = sorted(root.glob(f"**/{name}"))
        if len(matches) != 1:
            raise SystemExit(
                f"netfilter module {name} not found exactly once under "
                f"{root}: {[str(p) for p in matches]}")
        resolved[name] = matches[0]
    missing = sorted(set(scene.NETFILTER_MODULES) - set(resolved))
    if missing:
        raise SystemExit(f"netfilter module closure is incomplete: {missing}")
    if not resolved and scene.REQUIRES_NFT:
        raise SystemExit(
            f"profile {scene.NAT_BACKEND!r} requires nft but declares no netfilter "
            "module closure")
    return resolved


def lan_pool_capacity(scene):
    """Number of addresses the configured DHCP pool can hand out.

    Derived here (not copied into the scene) so the client's
    `LOIMI_LAN_POOL_CAPACITY` cannot drift from the pool the gateway is
    configured with.
    """
    start = ipaddress.IPv4Address(scene.LAN_POOL_START)
    end = ipaddress.IPv4Address(scene.LAN_POOL_END)
    return int(end) - int(start) + 1


def crate_sources():
    """Every workspace crate input that ends up in the gateway binary.

    `crates/*/src/**/*.rs` is collected recursively on purpose: a non-recursive
    `glob("*.rs")` silently omitted nested modules such as
    `crates/loimi-core/src/network_config/linux.rs`, so an edit to a nested
    module could not surface as manifest source drift.
    """
    crates = ROOT / "crates"
    return sorted([*crates.glob("*/Cargo.toml"), *crates.glob("*/src/**/*.rs")])


def role_sources():
    return sorted(path for path in (HARNESS / "roles").iterdir()
                  if path.is_file() and path.suffix in (".py", ".sh"))


def collect_sources(role):
    """Return the build/run inputs whose changes must invalidate this image.

    The evidence gate re-derives the compiled crate sources and the runtime
    harness files independently (`tests/product_vm/product_vm_evidence_check.py`)
    rather than importing this function, so the two sides can disagree.
    """
    if role not in ("gateway", "client", "upstream"):
        raise ValueError(f"unknown role: {role}")
    sources = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "Makefile",
               ROOT / "mk/common.mk", ROOT / "mk/product-vm.mk",
               ROOT / "harness/vm/build_initramfs.py", ROOT / "harness/vm/init.c",
               ROOT / "harness/product/poweroff.c", ROOT / "harness/product/init.sh",
               ROOT / "harness/product/constants.py",
               # The orchestrator defines the domains, mcast planes, receipts and
               # cleanup for this scene, so it is a runtime input of the run.
               ROOT / "harness/product/orchestrator.py",
               # This builder decides the role payload, env baking and the
               # serial marker order recorded below; hash it so a later edit
               # without a rebuild is caught as source drift.
               Path(__file__).resolve(), *role_sources()]
    if role == "gateway":
        # Only the gateway initramfs embeds the loimi binary and its library
        # closure, so only that manifest binds the Rust crate sources.
        sources += crate_sources()
    missing = [path for path in sources if not path.is_file()]
    if missing:
        raise SystemExit("manifest source missing: " + ", ".join(str(p) for p in missing))
    return sorted(set(sources))


def pack(rootfs, output):
    with open(output, "wb") as stream:
        find = subprocess.Popen(["find", ".", "-print0"], cwd=rootfs, stdout=subprocess.PIPE)
        cpio = subprocess.Popen(["cpio", "--null", "-o", "--owner", "0:0", "--format=newc"],
                                cwd=rootfs, stdin=find.stdout, stdout=subprocess.PIPE)
        gzip = subprocess.Popen(["gzip", "-9"], stdin=cpio.stdout, stdout=stream)
        find.stdout.close()
        cpio.stdout.close()
        codes = (find.wait(), cpio.wait(), gzip.wait())
        if codes != (0, 0, 0):
            raise SystemExit(f"initramfs packing failed: find={codes[0]} cpio={codes[1]} gzip={codes[2]}")


def copy_extras(rootfs, binaries, builder):
    """Copy extra binaries and their dynamic-library closure into rootfs."""
    present = [p for p in binaries if p.is_file()]
    links = builder.ldd_closure([os.path.realpath(p) for p in present])
    libdir = rootfs / "usr/lib"
    libdir.mkdir(parents=True, exist_ok=True)
    for soname, resolved in sorted(links.items()):
        target = libdir / Path(resolved).name
        if not target.exists():
            shutil.copy2(resolved, target)
        if Path(soname).name != Path(resolved).name and not (libdir / Path(soname).name).exists():
            (libdir / Path(soname).name).symlink_to(Path(resolved).name)
    for path in present:
        shutil.copy2(path, rootfs / "usr/bin" / path.name)


def copy_module(rootfs, module_path, dest_name):
    if module_path.is_file():
        shutil.copy2(module_path, rootfs / dest_name)
        return rootfs / dest_name
    return None


def write_gateway_config(rootfs):
    sys.path.insert(0, str(HARNESS))
    import constants  # noqa: E402
    (rootfs / "roles").mkdir(exist_ok=True)
    (rootfs / "roles" / "loimi.toml").write_text(constants.GATEWAY_CONFIG_TOML, encoding="utf-8")


def main(argv=None):
    run_id = os.environ.get("VERIFY_RUN_ID") or datetime.datetime.now(datetime.UTC).strftime("%Y%m%dT%H%M%S%f")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--role", choices=("gateway", "client", "upstream"), required=True)
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(argv)

    builder = load_vm_builder()
    output = (args.output or ROOT / f"artifacts/vm/product-{args.role}-{run_id}.img").resolve()
    work_root = output.parent / "product-initramfs-build"
    work = work_root / output.stem
    # A stale scratch tree is a build hazard (half-populated rootfs), but a
    # successful run leaves one behind. Re-running the same run-id must rebuild,
    # so any existing scratch tree for this output stem is discarded first. The
    # initramfs image and manifest are the evidence of record, not this dir.
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)

    base = work / "base.img"
    subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(ROOT),
                    "--output", str(base), "--keep-rootfs"], check=True)
    rootfs = work / "rootfs"

    # /init: static C dispatcher.
    init_c = HARNESS / "poweroff.c"
    cc = shutil.which("gcc") or shutil.which("cc")
    subprocess.run([cc, "-static", "-O2", "-o", str(rootfs / "init"), str(init_c)], check=True)

    # /init.sh + /roles.
    shutil.copy2(HARNESS / "init.sh", rootfs / "init.sh")
    (rootfs / "roles").mkdir(exist_ok=True)
    for script in sorted((HARNESS / "roles").iterdir()):
        if script.is_file() and script.suffix in (".py", ".sh"):
            shutil.copy2(script, rootfs / "roles" / script.name)
    for path in (rootfs / "init.sh", rootfs / "roles" / "gateway.sh",
                 rootfs / "roles" / "client.sh", rootfs / "roles" / "upstream.sh"):
        path.chmod(0o755)

    # Client environment: bake the fixed scene constants so client_checks.py can
    # read them without an external secret channel. Single source of truth stays
    # in constants.py; the file is generated at build time.
    sys.path.insert(0, str(HARNESS))
    import constants as scene  # noqa: E402
    env_lines = [
        f'export LOIMI_GATEWAY="{scene.GATEWAY_IP}"',
        # The client's own management-plane address, needed by the NAT check to
        # tell "went through the gateway" from "went directly".
        f'export LOIMI_CLIENT_IP="{scene.CLIENT_IP}"',
        f'export LOIMI_UPSTREAM="{scene.UPSTREAM_IP}"',
        f'export LOIMI_TOKEN="{scene.TOKEN}"',
        f'export LOIMI_MGMT_PORT="{scene.MGMT_PORT}"',
        f'export LOIMI_HTTP_PORT="{scene.HTTP_PORT}"',
        f'export LOIMI_ZONE="{scene.UPSTREAM_ZONE}"',
        f'export LOIMI_ANSWER="{scene.DNS_ANSWER}"',
        f'export LOIMI_GATEWAY_LAN="{scene.GATEWAY_LAN_IP}"',
        f'export LOIMI_CLIENT_LAN="{scene.CLIENT_LAN_IP}"',
        f'export LOIMI_LAN_PREFIXLEN="{scene.LAN_SUBNET.prefixlen}"',
        f'export LOIMI_CONTROL_PORT="{scene.CONTROL_PORT}"',
        # v0.3.0 DHCP/DNS/NAT plan. Baked from the same constants the gateway's
        # loimi.toml is generated from, so client and gateway cannot disagree
        # about the pool, the expected lease or the DNS zone.
        f'export LOIMI_LAN_CIDR="{scene.LAN_SUBNET}"',
        f'export LOIMI_LAN_POOL_START="{scene.LAN_POOL_START}"',
        f'export LOIMI_LAN_POOL_END="{scene.LAN_POOL_END}"',
        f'export LOIMI_LAN_POOL_CAPACITY="{lan_pool_capacity(scene)}"',
        f'export LOIMI_LAN_LEASE_SECONDS="{scene.LAN_LEASE_SECONDS}"',
        f'export LOIMI_LAN_ZONE="{scene.LAN_ZONE}"',
        # The backend the scene's gateway config names, so the client asserts the
        # NAT observation against the same single source of truth the config was
        # generated from. The *profile* is the contract here: a `none` binary
        # reports `none` and an empty (or `none`-only) available set, a
        # `netfilter` binary reports the escape hatch. A mismatch is a named
        # client failure rather than un-NATed traffic nobody checked.
        f'export LOIMI_NAT_BACKEND="{scene.NAT_BACKEND}"',
        # What the profile predicts the upstream fixture will observe for a
        # LAN-routed request: the client's own lease under `none` (forwarding),
        # the gateway's management address under `netfilter` (masquerade).
        f'export LOIMI_EXPECTED_LAN_PEER="{scene.EXPECTED_LAN_PEER}"',
        f'export LOIMI_MASQUERADE="{"true" if scene.MASQUERADE else "false"}"',
        f'export LOIMI_DHCP_MAC="{scene.CLIENT_DHCP_MAC}"',
        # Source-address validation (audit P0-A), baked from the same constants
        # the gateway config is generated from. The client must know the policy
        # word, the ingress it was written on, the reason prefix the status has
        # to carry, and how many datagrams of each kind to expect — otherwise the
        # probe would compare the gateway against numbers it made up itself.
        f'export LOIMI_SOURCE_VALIDATION_POLICY="{scene.SOURCE_VALIDATION_POLICY}"',
        f'export LOIMI_SOURCE_VALIDATION_INGRESS="{scene.WAN_INGRESS}"',
        f'export LOIMI_SOURCE_VALIDATION_STRICT_REASON="{scene.SOURCE_VALIDATION_STRICT_REASON}"',
        f'export LOIMI_SOURCE_VALIDATION_FORGED="{scene.SOURCE_VALIDATION_FORGED_SOURCE}"',
        f'export LOIMI_SOURCE_VALIDATION_CONTROL="{scene.SOURCE_VALIDATION_CONTROL_SOURCE}"',
        f'export LOIMI_SOURCE_VALIDATION_PORT="{scene.SOURCE_VALIDATION_PORT}"',
        f'export LOIMI_SOURCE_VALIDATION_FORGED_COUNT="{scene.SOURCE_VALIDATION_FORGED_COUNT}"',
        f'export LOIMI_SOURCE_VALIDATION_CONTROL_COUNT="{scene.SOURCE_VALIDATION_CONTROL_COUNT}"',
        f'export LOIMI_SOURCE_VALIDATION_WINDOW="{scene.SOURCE_VALIDATION_WINDOW_SECONDS}"',
    ]
    (rootfs / "roles" / "client_env.sh").write_text("\n".join(env_lines) + "\n", encoding="utf-8")

    # Gateway environment: the supervisor needs the LAN address to inject drift;
    # bake it from the same single source of truth. The netfilter module closure
    # is baked as an ordered list (empty for the default profile) so gateway.sh
    # can load the escape hatch's modules — or provably skip a step that its
    # build has nothing for — instead of discovering the difference when the
    # first API call needs an nftables table.
    gateway_env_lines = [
        f'export LOIMI_GATEWAY_LAN="{scene.GATEWAY_LAN_IP}"',
        f'export LOIMI_LAN_PREFIXLEN="{scene.LAN_SUBNET.prefixlen}"',
        f'export LOIMI_CONTROL_PORT="{scene.CONTROL_PORT}"',
        'export LOIMI_NETFILTER_MODULES="'
        + " ".join(scene.NETFILTER_MODULES) + '"',
        f'export LOIMI_NAT_BACKEND="{scene.NAT_BACKEND}"',
        # The gateway guest also needs the source-validation policy it is
        # supposed to have applied: `gateway.sh` reads the effective kernel value
        # back before the scene starts, so a slice that refused to start (or a
        # policy that silently did not take effect) is a guest-side failure seen
        # in the gateway's own serial, not a mystery on the client's side.
        f'export LOIMI_SOURCE_VALIDATION_POLICY="{scene.SOURCE_VALIDATION_POLICY}"',
        f'export LOIMI_SOURCE_VALIDATION_INGRESS="{scene.WAN_INGRESS}"',
        f'export LOIMI_SOURCE_VALIDATION_LAN_INGRESS="{scene.LAN_INGRESS}"',
    ]
    (rootfs / "roles" / "gateway_env.sh").write_text("\n".join(gateway_env_lines) + "\n", encoding="utf-8")

    # Networking/observability extras shared by all roles.
    extras = [Path("/usr/bin/ip"), Path("/usr/bin/ping"), Path("/usr/bin/insmod"),
              Path("/usr/bin/modprobe")]
    copy_extras(rootfs, extras, builder)

    # e1000 NIC module. It has no module dependencies (modinfo -F depends is
    # empty); virtio_net would additionally require net_failover, so e1000 is the
    # self-contained choice for a direct-boot guest.
    module_dir = Path(f"/usr/lib/modules/{os.uname().release}/kernel/drivers/net/ethernet/intel/e1000")
    module = module_dir / "e1000.ko.zst" if (module_dir / "e1000.ko.zst").is_file() else module_dir / "e1000.ko"
    packed_module = copy_module(rootfs, module, "e1000.ko.zst" if module.name.endswith(".zst") else "e1000.ko")

    # Gateway-only extras: the loimi binary, and (escape hatch only) the nftables
    # tool with its library closure and the netfilter module set.
    # The binary is the *profile-scoped* copy (`constants.GATEWAY_BINARY`), not
    # `target/release/loimi`: both profiles build the same package, so a rebuild
    # of the other profile would otherwise replace the binary this image embeds.
    gateway_binary = ROOT / scene.GATEWAY_BINARY
    gateway_sha256 = None
    gateway_bytes = None
    netfilter_modules = []
    nft_sha256 = None
    if args.role == "gateway":
        if scene.REQUIRES_NFT:
            # `nft` is what `NatController` shells out to (argument vectors, never
            # a shell). The direct-boot guest has no package manager, so the
            # binary and every shared library it needs must be baked in.
            nft = Path(shutil.which("nft") or "/usr/bin/nft")
            if not nft.is_file():
                raise SystemExit("missing `nft`; the LAN slice cannot own its table without it")
            copy_extras(rootfs, [nft], builder)
            nft_sha256 = sha256(nft)
            # The kernel builds nf_tables/netfilter as modules and there is no
            # udev or /lib/modules tree in the guest, so nothing can load them on
            # demand. Bake the exact dependency closure
            # `modprobe --show-depends nft_masq` reports and let gateway.sh insmod
            # them in order. The lookup is a separate function so its fail-closed
            # contract is unit-testable without building an image.
            resolved = required_module_files()
            if sorted(resolved) != sorted(scene.NETFILTER_MODULES):
                raise SystemExit(
                    "netfilter module closure mismatch: "
                    f"{sorted(resolved)} != {sorted(scene.NETFILTER_MODULES)}")
            for name in scene.NETFILTER_MODULES:
                shutil.copy2(resolved[name], rootfs / name)
                netfilter_modules.append(name)
        elif scene.NETFILTER_MODULES:
            raise SystemExit(
                f"profile {scene.NAT_BACKEND!r} bakes netfilter modules but declares "
                "no nft requirement")
        if not gateway_binary.is_file():
            raise SystemExit(f"missing {gateway_binary}; run make product-build first")
        copy_extras(rootfs, [gateway_binary], builder)
        write_gateway_config(rootfs)
        gateway_sha256 = sha256(gateway_binary)
        gateway_bytes = gateway_binary.stat().st_size

    # Upstream-only extra: the return route the forwarding profile needs, plus
    # the injection route and the spoof/control identities the source-validation
    # probe uses. Both are baked as data so `upstream.sh` installs exactly the
    # routes the profile names and the injection code cannot invent its own
    # addresses.
    if args.role == "upstream":
        route_prefix, route_nexthop = (scene.UPSTREAM_RETURN_ROUTE
                                       if scene.UPSTREAM_RETURN_ROUTE else ("", ""))
        forge_prefix, forge_nexthop = scene.UPSTREAM_FORGE_ROUTE
        upstream_env_lines = [
            f'export LOIMI_UPSTREAM_RETURN_PREFIX="{route_prefix}"',
            f'export LOIMI_UPSTREAM_RETURN_NEXTHOP="{route_nexthop}"',
            f'export LOIMI_NAT_BACKEND="{scene.NAT_BACKEND}"',
            f'export LOIMI_FORGE_PREFIX="{forge_prefix}"',
            f'export LOIMI_FORGE_NEXTHOP="{forge_nexthop}"',
            f'export LOIMI_SOURCE_VALIDATION_FORGED="{scene.SOURCE_VALIDATION_FORGED_SOURCE}"',
            f'export LOIMI_SOURCE_VALIDATION_CONTROL="{scene.SOURCE_VALIDATION_CONTROL_SOURCE}"',
            f'export LOIMI_SOURCE_VALIDATION_PORT="{scene.SOURCE_VALIDATION_PORT}"',
            f'export LOIMI_SOURCE_VALIDATION_INGRESS="{scene.WAN_INGRESS}"',
            f'export LOIMI_SOURCE_VALIDATION_FORGED_COUNT="{scene.SOURCE_VALIDATION_FORGED_COUNT}"',
            f'export LOIMI_SOURCE_VALIDATION_CONTROL_COUNT="{scene.SOURCE_VALIDATION_CONTROL_COUNT}"',
            f'export LOIMI_CLIENT_LAN="{scene.CLIENT_LAN_IP}"',
        ]
        (rootfs / "roles" / "upstream_env.sh").write_text(
            "\n".join(upstream_env_lines) + "\n", encoding="utf-8")

    pack(rootfs, output)

    sys.path.insert(0, str(HARNESS))
    import constants  # noqa: E402
    constants.validate()

    sources = collect_sources(args.role)
    manifest = {
        "schema_version": 1,
        "role": args.role,
        "output": str(output),
        "sha256": sha256(output),
        "bytes": output.stat().st_size,
        "build_command": [sys.executable, str(Path(__file__).resolve()),
                          "--role", args.role, "--output", str(output)],
        "toolchain": {
            "python": builder.tool_version([sys.executable, "--version"]),
            "gcc": builder.tool_version([shutil.which("gcc") or "gcc", "--version"]),
            "make": builder.tool_version(["make", "--version"]),
        },
        "repository": builder.git_info(ROOT),
        "sources": {str(path.relative_to(ROOT)): sha256(path) for path in sorted(set(sources))},
        "bitwise_deterministic": False,
        "bitwise_note": "gzip embeds a timestamp; identical sources may produce different bytes.",
        # The profile the image was built for is part of the evidence: "which
        # backend was proved" cannot be re-derived from the image, and a manifest
        # that omitted it would let a `none` forwarding run be compared against an
        # escape-hatch masquerade run without the difference being visible.
        # `nat_backend`/`masquerade` are what the baked config names;
        # `nat_features` is what the build asked cargo for; `nft_sha256` and
        # `netfilter_modules` are what the image actually contains (all empty for
        # the default profile, which needs neither).
        "gateway": {"binary_sha256": gateway_sha256, "binary_bytes": gateway_bytes,
                    "nft_sha256": nft_sha256,
                    "netfilter_modules": netfilter_modules,
                    "nat_backend": scene.NAT_BACKEND,
                    "masquerade": scene.MASQUERADE,
                    "nat_features": list(scene.NAT_FEATURES)},
        "profile": {
            "backend": scene.NAT_BACKEND,
            "masquerade": scene.MASQUERADE,
            "expected_lan_peer": scene.EXPECTED_LAN_PEER,
            "upstream_return_route": (None if scene.UPSTREAM_RETURN_ROUTE is None
                                      else list(scene.UPSTREAM_RETURN_ROUTE)),
            # The reverse-path policy the baked config states, and the ingress it
            # was written on. Bound here so "this image ran with source
            # validation configured" is a manifest fact the evidence gate can
            # compare against the run's own status observation, rather than
            # something a later reader has to take on trust from the constants
            # module that produced both sides.
            "source_validation": scene.SOURCE_VALIDATION_POLICY,
            "wan_interfaces": [scene.WAN_INGRESS],
        },
        "network": {
            "subnet": str(constants.SUBNET),
            "gateway": constants.GATEWAY_IP,
            "client": constants.CLIENT_IP,
            "upstream": constants.UPSTREAM_IP,
            "dns_answer": constants.DNS_ANSWER,
            "mcast_address": constants.MCAST_ADDRESS,
            "lan_subnet": str(constants.LAN_SUBNET),
            "lan_gateway": constants.GATEWAY_LAN_IP,
            "lan_client": constants.CLIENT_LAN_IP,
            "lan_mcast_address": constants.MCAST_LAN_ADDRESS,
        },
        # What this profile's run must see, in contract order. The profile
        # substitutes one client marker, so the manifest names the *active*
        # contract rather than the superset.
        "serial_markers": constants.active_markers(),
        "nic_module": None if packed_module is None else str(packed_module.relative_to(rootfs)),
    }
    Path(str(output) + ".manifest.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"status": "passed", "role": args.role, "output": str(output),
                      "bytes": output.stat().st_size, "sha256": manifest["sha256"]}))


if __name__ == "__main__":
    main()
