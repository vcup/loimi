#!/usr/bin/env python3
"""Boot two isolated KVM guests against one ext4 Loimi network state disk.

Uses the running x86_64 Linux kernel and its module tree, like the product VM
harness. This checks desired network state and explicit reconciliation, not
DHCP, LAN service, or abrupt power-loss durability.
"""

import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

from build_initramfs import ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack

STATE_DISK = "state.ext4"
MARKER = "LOIMI_COLD_BOOT="
ADDRESS = "192.0.2.77"
GUEST_INIT = """#!/bin/sh
set -eu
while read -r module; do insmod "$module"; done < /cold-boot-modules
mkdir /state
mount -t ext4 /dev/vda /state
ip link set lo up
ip link add cold0 type dummy
rc=0
python3 /cold-boot-guest.py || rc=$?
umount /state
exit "$rc"
"""

# This token is a fixture, used solely on loopback in a guest with no NIC.
TOKEN = "loimi-cold-boot-test-token-0123456789abcdef"
CONFIG = f'''schema 1
management {{
listen "127.0.0.1:8443"
token "{TOKEN}"
}}
dns {{
upstream "127.0.0.1:9"
timeout-ms 500
}}
network {{
state-path "/state/network.toml"
}}
'''

GUEST_CHECKS = f"TOKEN = {TOKEN!r}\nADDRESS = {ADDRESS!r}\nMARKER = {MARKER!r}\n" + '''
import hashlib
import http.client
import json
import subprocess
import time
from pathlib import Path

STATE = Path("/state/network.toml")
CONFIG_API = "/api/v1/network/interfaces/if-cold0/config"
CIDR = {"address": ADDRESS, "prefixlen": 32}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def api(method, path, data=None):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    try:
        conn.request(method, path, json.dumps(data) if data is not None else None,
                     {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
        response = conn.getresponse()
        body = response.read()
        require(response.status == 200, f"{method} {path}: {response.status} {body!r}")
        return json.loads(body)
    finally:
        conn.close()


def has_address(items, api_view=False):
    key = "address" if api_view else "local"
    return any(item.get(key) == ADDRESS and item.get("prefixlen") == 32 for item in items)


def kernel_address_present():
    interfaces = json.loads(subprocess.check_output(["ip", "-j", "address", "show", "dev", "cold0"]))
    require(len(interfaces) == 1 and interfaces[0]["ifname"] == "cold0", interfaces)
    return has_address(interfaces[0]["addr_info"])


def wait_ready(server):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline and server.poll() is None:
        try:
            require(api("GET", "/healthz")["status"] == "ok", "Loimi is unhealthy")
            return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"Loimi failed to become ready (exit={server.poll()})")


def main():
    phase, = [word.split("=", 1)[1] for word in Path("/proc/cmdline").read_text().split()
              if word.startswith("loimi.cold_boot=")]
    require(phase in {"write", "read"}, f"unknown cold-boot phase {phase}")
    boot_id = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    mount = [entry.split(" - ", 1)[1].split()[:2]
             for entry in Path("/proc/self/mountinfo").read_text().splitlines()
             if entry.split()[4] == "/state"]
    require(mount == [["ext4", "/dev/vda"]], f"unexpected state mount: {mount}")
    require(STATE.is_file() == (phase == "read"), f"unexpected state-file presence on {phase}")
    before = kernel_address_present()
    require(not before, "test address was present before starting Loimi")
    server = subprocess.Popen(["loimi", "serve", "--config", "/cold-boot.kdl"])
    try:
        wait_ready(server)
        view = api("GET", CONFIG_API)
        require(view["config_revision"] == ("net-0" if phase == "write" else "net-1"), view)
        if phase == "write":
            require(not view["desired"]["addresses"], view)
            view = api("PUT", CONFIG_API,
                       {"expected_revision": "net-0", "admin_up": True, "ipv4": CIDR})
        require(view["config_revision"] == "net-1", view)
        require(view["desired"]["admin_state"] == "up", view)
        require(has_address(view["desired"]["addresses"], api_view=True), view)
        state_digest = hashlib.sha256(STATE.read_bytes()).hexdigest()
        if phase == "read":
            api("POST", "/api/v1/network/reconcile", {"confirm_irreversible": False})
        after = kernel_address_present()
        require(after == (phase == "read"), f"unexpected test address presence after {phase}")
    finally:
        server.terminate()
        try:
            require(server.wait(timeout=8) == 0, "Loimi did not exit cleanly")
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
            raise
    print(MARKER + json.dumps({"phase": phase, "boot_id": boot_id, "filesystem": "ext4",
                               "revision": view["config_revision"], "state_sha256": state_digest,
                               "kernel_address_before": before, "kernel_address_after": after}), flush=True)


main()
'''


def include_modules(rootfs, extra_modules=()):
    """Bundle the running kernel's ordered module closure without loading it on the host."""
    paths = dict.fromkeys(
        line.split()[1]
        for name in ("virtio_pci", "virtio_blk", "ext4", "dummy", *extra_modules)
        for line in subprocess.check_output(
            ["modprobe", "--show-depends", "--ignore-install", name], text=True, timeout=10,
        ).splitlines()
        if line.startswith("insmod ")
    )
    (rootfs / "cold-modules").mkdir()
    modules = []
    for path in map(Path, paths):
        guest_path = "/cold-modules/" + path.name
        shutil.copy2(path, rootfs / guest_path.lstrip("/"))
        modules.append(guest_path + "\n")
    (rootfs / "cold-boot-modules").write_text("".join(modules), encoding="utf-8")


def build_initramfs(binary, output, scratch, extra_modules=()):
    builder = load_vm_builder()
    empty_repo = scratch / "empty-repo"
    empty_repo.mkdir()
    subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(empty_repo),
                    "--output", str(scratch / "base.img"), "--keep-rootfs",
                    "--init-c", str(Path(__file__).with_name("poweroff.c"))],
                   check=True, timeout=90)
    rootfs = scratch / "rootfs"
    extras = [Path(shutil.which(name)) for name in ("mount", "umount", "ip", "insmod")]
    # Staging under a fixed filename also avoids basename collisions with guest tools.
    shutil.copy2(binary, scratch / "loimi")
    copy_extras(rootfs, [*extras, scratch / "loimi"], builder)
    include_modules(rootfs, extra_modules)
    for name, contents in (("init.sh", GUEST_INIT), ("cold-boot.kdl", CONFIG),
                           ("cold-boot-guest.py", GUEST_CHECKS)):
        (rootfs / name).write_text(contents, encoding="utf-8")
    pack(rootfs, output)


def boot(qemu, directory, kernel, initramfs, phase, timeout):
    log = directory / f"{phase}.serial.log"
    with log.open("wb") as stream:
        try:
            subprocess.run([
                qemu, "-accel", "kvm", "-cpu", "host", "-m", "512", "-nodefaults",
                "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
                "-no-reboot", "-kernel", str(kernel), "-initrd", str(initramfs),
                "-drive", f"file={STATE_DISK},format=raw,if=virtio,cache=none",
                "-append", f"console=ttyS0 panic=1 loimi.cold_boot={phase}",
            ], cwd=directory, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT,
               check=True, timeout=timeout)
        except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
            raise RuntimeError(f"{phase} QEMU boot failed: {error}; see {log}") from None
    lines = log.read_text(errors="replace").splitlines()
    markers = [line.removeprefix(MARKER) for line in lines if line.startswith(MARKER)]
    results = [line for line in lines if line.startswith("LOIMI_VM_RESULT=")]
    if len(markers) != 1 or results != ["LOIMI_VM_RESULT=0"]:
        raise RuntimeError(f"{phase} guest checks or shutdown failed; see {log}")
    evidence = json.loads(markers[0])
    if (evidence["phase"] != phase or evidence["filesystem"] != "ext4"
            or evidence["revision"] != "net-1" or evidence["kernel_address_before"] is not False
            or evidence["kernel_address_after"] is not (phase == "read")):
        raise RuntimeError(f"{phase} guest evidence did not match the contract; see {log}")
    if uuid.UUID(evidence["boot_id"]).int == 0:
        raise RuntimeError(f"{phase} guest reported an invalid boot ID; see {log}")
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi",
                        help="Loimi binary (default: target/release/loimi)")
    parser.add_argument("--kernel", type=Path,
                        default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"),
                        help="image of the running kernel (for matching modules)")
    parser.add_argument("--output-dir", type=Path,
                        help="new directory for image, serial logs and summary")
    parser.add_argument("--timeout-seconds", type=float, default=60, help="timeout for each boot")
    args = parser.parse_args()
    if not math.isfinite(args.timeout_seconds) or args.timeout_seconds <= 0:
        parser.error("--timeout-seconds must be finite and positive")
    binary, kernel = args.binary.resolve(), args.kernel.resolve()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error(f"missing executable {binary}; build loimi first")
    if not kernel.is_file():
        parser.error(f"missing running-kernel image {kernel}")
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        parser.error("/dev/kvm is not accessible; this smoke does not fall back to software emulation")
    for tool in ("qemu-system-x86_64", "mkfs.ext4", "modprobe", "mount", "umount", "ip", "insmod"):
        if not shutil.which(tool):
            parser.error(f"required host tool not found: {tool}")

    try:
        if args.output_dir:
            directory = args.output_dir.resolve()
            directory.mkdir(parents=True, exist_ok=False)
        else:
            parent = ROOT / "artifacts/product-cold-boot"
            parent.mkdir(parents=True, exist_ok=True)
            directory = Path(tempfile.mkdtemp(prefix="run-", dir=parent))
        print(f"cold boot evidence: {directory}", flush=True)
        disk = directory / STATE_DISK
        with disk.open("xb") as stream:
            stream.truncate(32 * 1024 * 1024)
        subprocess.run(["mkfs.ext4", "-q", "-F", str(disk)], check=True, timeout=15)
        with tempfile.TemporaryDirectory(prefix="build-", dir=directory) as temporary:
            scratch = Path(temporary)
            initramfs = scratch / "cold-boot.img"
            build_initramfs(binary, initramfs, scratch)
            qemu = shutil.which("qemu-system-x86_64")
            written = boot(qemu, directory, kernel, initramfs, "write", args.timeout_seconds)
            read = boot(qemu, directory, kernel, initramfs, "read", args.timeout_seconds)
        if written["boot_id"] == read["boot_id"] or written["state_sha256"] != read["state_sha256"]:
            raise RuntimeError("expected distinct Linux boot IDs and identical pre-reconcile state digests")
        summary = {"status": "passed", "accelerator": "kvm", "scope": "network desired state",
                   "address": f"{ADDRESS}/32", "state_disk": disk.name, "boots": [written, read]}
        (directory / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(summary))
        return 0
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"cold boot smoke failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
