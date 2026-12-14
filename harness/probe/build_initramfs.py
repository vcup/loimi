#!/usr/bin/env python3
"""Build a self-contained direct-boot initramfs for the Rust/Aya TC probe."""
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
        assert find.wait() == 0 and cpio.wait() == 0 and gzip.wait() == 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    run_id = os.environ.get("VERIFY_RUN_ID") or datetime.datetime.now(datetime.UTC).strftime("%Y%m%dT%H%M%S%f")
    parser.add_argument("--output", type=Path, default=ROOT / f"artifacts/vm/probe-initramfs-{run_id}.img")
    args = parser.parse_args(argv)
    output = args.output.resolve()
    builder = load_vm_builder()
    work = output.parent / "probe-initramfs-build"
    work.mkdir(parents=True, exist_ok=True)
    base = work / "base.img"
    subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(ROOT), "--output", str(base),
                    "--keep-rootfs"], check=True)
    rootfs = work / "rootfs"
    probe = ROOT / "target/probes/release/loimi-bpf-probe"
    init = ROOT / "target/probes/release/loimi-probe-init"
    obj = ROOT / "target/probes/bpfel-unknown-none/release/loimi-probe-ebpf"
    for path in (probe, init, obj):
        if not path.is_file():
            raise SystemExit(f"missing {path}; run make probe-build")
    (rootfs / "probe").mkdir(exist_ok=True)
    shutil.copy2(probe, rootfs / "probe/loimi-bpf-probe")
    shutil.copy2(obj, rootfs / "probe/loimi-probe-ebpf")
    shutil.copy2(init, rootfs / "init")

    extras = [Path("/usr/bin/ip"), Path("/usr/bin/ping"), Path("/usr/bin/modprobe"), probe, init]
    extras = [path for path in extras if path.is_file()]
    links = builder.ldd_closure([os.path.realpath(path) for path in extras])
    libdir = rootfs / "usr/lib"
    libdir.mkdir(parents=True, exist_ok=True)
    for soname, resolved in sorted(links.items()):
        target = libdir / Path(resolved).name
        if not target.exists():
            shutil.copy2(resolved, target)
        if Path(soname).name != Path(resolved).name and not (libdir / Path(soname).name).exists():
            (libdir / Path(soname).name).symlink_to(Path(resolved).name)
    for path in extras[:3]:
        shutil.copy2(path, rootfs / "usr/bin" / path.name)
    veth = Path(f"/usr/lib/modules/{os.uname().release}/kernel/drivers/net/veth.ko.zst")
    if veth.is_file():
        shutil.copy2(veth, rootfs / "veth.ko.zst")
    pack(rootfs, output)
    manifest = {
        "schema_version": 1, "output": str(output), "sha256": sha256(output),
        "bytes": output.stat().st_size,
        "build_command": [sys.executable, str(Path(__file__).resolve()), "--output", str(output)],
        "toolchain": {
            "python": builder.tool_version([sys.executable, "--version"]),
            "gcc": builder.tool_version([shutil.which("gcc") or "gcc", "--version"]),
            "make": builder.tool_version(["make", "--version"]),
            "rustc": builder.tool_version(["rustc", "--version"]),
            "bpf_linker": builder.tool_version(["bpf-linker", "--version"]),
        },
        "repository": builder.git_info(ROOT),
        "sources": {str(path.relative_to(ROOT)): sha256(path) for path in sorted(
            [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "Makefile", ROOT / "mk/probes/tcx.mk",
             ROOT / "mk/common.mk", ROOT / "probes/Cargo.toml", ROOT / "probes/Cargo.lock",
             *ROOT.glob("probes/**/*.rs"), *ROOT.glob("harness/probe/*.py"),
             *ROOT.glob("harness/probe/*.sh")])},
        "bitwise_deterministic": False,
        "bitwise_note": "gzip embeds a timestamp; identical sources may produce different bytes.",
        "network": "isolated netns loimi-probe-ns; veth peer loimi-peer0 pings host loimi0",
        "serial_markers": ["LOIMI_STAGE_STATIC_EXIT=negative_control",
                           "LOIMI_STAGE_INTEGRATION_EXIT=positive_run",
                           "LOIMI_STAGE_BUILD_EXIT=inspect", "LOIMI_VM_RESULT"],
    }
    Path(str(output) + ".manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"status": "passed", "output": str(output), "bytes": output.stat().st_size,
                      "sha256": manifest["sha256"]}))


if __name__ == "__main__":
    main()
