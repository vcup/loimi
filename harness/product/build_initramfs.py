#!/usr/bin/env python3
"""Build a role-specific initramfs for the v0.1.0 multi-VM product scene.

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
    if work.exists():
        raise SystemExit(f"work directory already exists: {work}")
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
        f'export LOIMI_UPSTREAM="{scene.UPSTREAM_IP}"',
        f'export LOIMI_TOKEN="{scene.TOKEN}"',
        f'export LOIMI_MGMT_PORT="{scene.MGMT_PORT}"',
        f'export LOIMI_HTTP_PORT="{scene.HTTP_PORT}"',
        f'export LOIMI_ZONE="{scene.UPSTREAM_ZONE}"',
        f'export LOIMI_ANSWER="{scene.DNS_ANSWER}"',
    ]
    (rootfs / "roles" / "client_env.sh").write_text("\n".join(env_lines) + "\n", encoding="utf-8")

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

    # Gateway-only extras: the loimi binary and its library closure.
    gateway_binary = ROOT / "target/release/loimi"
    gateway_sha256 = None
    gateway_bytes = None
    if args.role == "gateway":
        if not gateway_binary.is_file():
            raise SystemExit(f"missing {gateway_binary}; run make product-build first")
        copy_extras(rootfs, [gateway_binary], builder)
        write_gateway_config(rootfs)
        gateway_sha256 = sha256(gateway_binary)
        gateway_bytes = gateway_binary.stat().st_size

    pack(rootfs, output)

    sys.path.insert(0, str(HARNESS))
    import constants  # noqa: E402
    constants.validate()

    role_sources = [p for p in (HARNESS / "roles").iterdir() if p.is_file() and p.suffix in (".py", ".sh")]
    sources = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "Makefile",
               ROOT / "mk/common.mk", ROOT / "mk/product-vm.mk",
               ROOT / "harness/vm/build_initramfs.py", ROOT / "harness/vm/init.c",
               ROOT / "harness/product/poweroff.c", ROOT / "harness/product/init.sh",
               ROOT / "harness/product/constants.py", *role_sources]
    if args.role == "gateway":
        sources += [ROOT / "crates/loimi/Cargo.toml", ROOT / "crates/loimi-core/Cargo.toml",
                    *sorted((ROOT / "crates/loimi-core/src").glob("*.rs")),
                    *sorted((ROOT / "crates/loimi/src").glob("*.rs"))]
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
        "gateway": {"binary_sha256": gateway_sha256, "binary_bytes": gateway_bytes},
        "network": {
            "subnet": str(constants.SUBNET),
            "gateway": constants.GATEWAY_IP,
            "client": constants.CLIENT_IP,
            "upstream": constants.UPSTREAM_IP,
            "dns_answer": constants.DNS_ANSWER,
            "mcast_address": constants.MCAST_ADDRESS,
        },
        "serial_markers": constants.MARKERS,
        "nic_module": None if packed_module is None else str(packed_module.relative_to(rootfs)),
    }
    Path(str(output) + ".manifest.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"status": "passed", "role": args.role, "output": str(output),
                      "bytes": output.stat().st_size, "sha256": manifest["sha256"]}))


if __name__ == "__main__":
    main()
