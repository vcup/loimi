#!/usr/bin/env python3
"""Package the Rust bpf_timer lifecycle probe for the generic direct-boot lifecycle."""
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
        find_code = find.wait()
        cpio_code = cpio.wait()
        gzip_code = gzip.wait()
        if (find_code, cpio_code, gzip_code) != (0, 0, 0):
            raise SystemExit(f"initramfs packing failed: find={find_code}, cpio={cpio_code}, gzip={gzip_code}")


def main(argv=None):
    run_id = os.environ.get("VERIFY_RUN_ID") or datetime.datetime.now(datetime.UTC).strftime("%Y%m%dT%H%M%S%f")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / f"artifacts/vm/timer-initramfs-{run_id}.img")
    args = parser.parse_args(argv)
    output = args.output.resolve()
    builder = load_vm_builder()
    work_root = output.parent / "timer-initramfs-build"
    work = work_root / output.stem
    if work.exists():
        raise SystemExit(f"work directory already exists: {work}")
    work.mkdir(parents=True)
    base = work / "base.img"
    subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(ROOT), "--output", str(base),
                    "--keep-rootfs"], check=True)
    rootfs = work / "rootfs"
    probe = ROOT / "target/probes/release/loimi-timer-probe"
    init = ROOT / "target/probes/release/loimi-timer-probe-init"
    obj = ROOT / "target/probes/bpfel-unknown-none/release/loimi-timer-probe-ebpf"
    for path in (probe, init, obj):
        if not path.is_file():
            raise SystemExit(f"missing {path}; run make timer-probe-build")
    (rootfs / "probe").mkdir(exist_ok=True)
    shutil.copy2(probe, rootfs / "probe/loimi-timer-probe")
    packed_object = rootfs / "probe/loimi-timer-probe-ebpf"
    shutil.copy2(obj, packed_object)
    packed_object_sha256 = sha256(packed_object)
    packed_object_bytes = packed_object.stat().st_size
    if packed_object_sha256 != sha256(obj) or packed_object_bytes != obj.stat().st_size:
        raise SystemExit("packed timer object differs from the built source object")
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
    sources = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "Makefile", ROOT / "mk/probes/timer.mk",
               ROOT / "mk/common.mk", ROOT / "harness/probe/toolchain.sh",
               ROOT / "probes/Cargo.toml", ROOT / "probes/Cargo.lock",
               ROOT / "probes/loimi-timer-probe/Cargo.toml", *ROOT.glob("probes/loimi-timer-probe/src/*.rs"),
               ROOT / "probes/loimi-timer-probe-ebpf/Cargo.toml", ROOT / "probes/loimi-timer-probe-ebpf/src/main.rs",
               ROOT / "probes/loimi-timer-probe-init/Cargo.toml", ROOT / "probes/loimi-timer-probe-init/src/main.rs",
               ROOT / "probes/loimi-probe-init/Cargo.toml", ROOT / "probes/loimi-probe-init/src/lib.rs",
               *ROOT.glob("harness/timer-probe/*.py"), *ROOT.glob("harness/timer-probe/*.sh")]
    manifest = {
        "schema_version": 1, "output": str(output), "sha256": sha256(output),
        "bytes": output.stat().st_size,
        "object_sha256": sha256(obj), "object_bytes": obj.stat().st_size,
        "packed_object_sha256": packed_object_sha256,
        "packed_object_bytes": packed_object_bytes,
        "build_command": [sys.executable, str(Path(__file__).resolve()), "--output", str(output)],
        "toolchain": {
            "python": builder.tool_version([sys.executable, "--version"]),
            "gcc": builder.tool_version([shutil.which("gcc") or "gcc", "--version"]),
            "make": builder.tool_version(["make", "--version"]),
            "rustc": builder.tool_version(["rustc", "--version"]),
            "bpf_linker": builder.tool_version(["bpf-linker", "--version"]),
        },
        "repository": builder.git_info(ROOT),
        "sources": {str(path.relative_to(ROOT)): sha256(path) for path in sorted(set(sources))},
        "bitwise_deterministic": False,
        "bitwise_note": "gzip embeds a timestamp; identical sources may produce different bytes.",
        "network": "isolated netns loimi-probe-ns; veth peer loimi-peer0 pings host loimi0",
        "serial_markers": ["LOIMI_TIMER_UNINITIALISED_DELTA", "LOIMI_TIMER_START_CONTROL",
                           "LOIMI_TIMER_GROWTH_DELTA", "LOIMI_TIMER_FREEZE_DELTA",
                           "LOIMI_TIMER_REARM_GROWTH_DELTA", "LOIMI_TIMER_REARM_FREEZE_DELTA",
                           "LOIMI_TIMER_FAILURE_CLEANUP_DELTA", "LOIMI_TIMER_POST_DETACH_DELTA",
                           "LOIMI_TIMER_DETAIL",
                           "LOIMI_STAGE_STATIC_EXIT", "LOIMI_STAGE_INTEGRATION_EXIT",
                           "LOIMI_STAGE_BUILD_EXIT", "LOIMI_VM_RESULT"],
    }
    Path(str(output) + ".manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"status": "passed", "output": str(output), "bytes": output.stat().st_size,
                      "sha256": manifest["sha256"]}))


if __name__ == "__main__":
    main()
