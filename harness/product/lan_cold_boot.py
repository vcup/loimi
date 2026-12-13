#!/usr/bin/env python3
"""Verify a live DHCPv4 binding survives an orderly KVM power-off and cold boot.

The gateway and a fresh client network namespace share a guest-only veth link.
This tests lease persistence and recovery, not abrupt power loss, upstream DNS,
forwarding, or NAT. The guest has no QEMU NIC or host network dependency.
"""

import argparse
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

from cold_boot import ROOT, STATE_DISK, TOKEN, VM_BUILDER, copy_extras, include_modules, load_vm_builder, pack

MARKER = "LOIMI_LAN_COLD_BOOT="
CLIENT_MAC = "02:00:00:00:14:64"
CLIENT_IP = "10.14.0.100"
GATEWAY = "10.14.0.1"
LEASE_SECONDS = 3600
HARNESS = Path(__file__).resolve().parent

CONFIG = f"""version = 1
[management]
listen = "127.0.0.1:8443"
token = "{TOKEN}"
[dns]
upstreams = ["127.0.0.1:9"]
timeout_ms = 500
[network]
state_path = "/state/network.toml"
[lan]
enabled = true
interface = "lan0"
address = "{GATEWAY}/24"
pool_start = "{CLIENT_IP}"
pool_end = "10.14.0.110"
lease_path = "/state/leases.toml"
forwarding_state_path = "/state/forwarding.toml"
lease_seconds = {LEASE_SECONDS}
dns_upstreams = ["127.0.0.1:9"]
masquerade = false
nat_backend = "none"
source_validation = "off"
"""

GUEST_INIT = f"""#!/bin/sh
set -eu
while read -r module; do insmod "$module"; done < /cold-boot-modules
mkdir /state
mount -t ext4 /dev/vda /state
ip link set lo up
mkdir -p /var/run
ip netns add client
ip link add lan0 type veth peer name eth1 netns client
ip addr add {GATEWAY}/24 dev lan0
ip link set lan0 up
ip route replace 255.255.255.255/32 dev lan0
ip -n client link set eth1 address {CLIENT_MAC} up
rc=0
python3 /lan-cold-boot-guest.py || rc=$?
ip netns del client
umount /state
exit "$rc"
"""

GUEST_CHECKS = f"""TOKEN = {TOKEN!r}
MARKER = {MARKER!r}
CLIENT_MAC = {CLIENT_MAC!r}
CLIENT_IP = {CLIENT_IP!r}
GATEWAY = {GATEWAY!r}
LEASE_SECONDS = {LEASE_SECONDS}
""" + '''
import hashlib
import http.client
import json
import subprocess
import time
from pathlib import Path

LEASE_FILE = Path("/state/leases.toml")
LAN_API = "/api/v1/lan/"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def api(path, method="GET"):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    try:
        conn.request(method, path, headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        body = response.read()
        require(response.status == 200, f"{method} {path}: {response.status} {body!r}")
        return json.loads(body)
    finally:
        conn.close()


def wait_ready(server):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline and server.poll() is None:
        try:
            require(api("/healthz")["status"] == "ok", "Loimi is unhealthy")
            return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"Loimi did not become ready (exit={server.poll()})")


def lease_book(expected_count):
    book = api(LAN_API + "leases")
    entries = book["leases"]
    require(book["opened"] is True and book["summary"]["bound"] == len(entries) == expected_count, book)
    if not entries:
        return None
    lease, = entries
    require(lease["client"] == "hw:" + CLIENT_MAC and lease["state"] == "bound"
            and lease["address"] == CLIENT_IP and lease["seconds_remaining"] > 0, lease)
    return lease


def client_link():
    link, = json.loads(subprocess.check_output(
        ["ip", "-n", "client", "-j", "address", "show", "dev", "eth1"]))
    require(link["address"] == CLIENT_MAC, link)
    return link


def exchange():
    link = client_link()
    require(not any(item["family"] == "inet" for item in link["addr_info"]), link)
    client = subprocess.run(["ip", "netns", "exec", "client", "python3",
                             "/dhcp_client.py", "--interface", "eth1",
                             "--mac", CLIENT_MAC, "--timeout", "8", "--apply"],
                            text=True, stdout=subprocess.PIPE, timeout=20)
    print(client.stdout, end="", flush=True)
    client.check_returncode()
    ack, = [line.removeprefix("LOIMI_DHCP_ACK=") for line in client.stdout.splitlines()
            if line.startswith("LOIMI_DHCP_ACK=")]
    facts = dict(pair.split("=", 1) for pair in ack.split())
    require(facts == {"address": CLIENT_IP, "mask": "255.255.255.0/24", "router": GATEWAY,
                      "dns": GATEWAY, "lease_seconds": str(LEASE_SECONDS),
                      "arrived_on_ifindex": str(link["ifindex"])}, facts)
    addresses = client_link()["addr_info"]
    require([(item["local"], item["prefixlen"]) for item in addresses if item["family"] == "inet"]
            == [(CLIENT_IP, 24)], addresses)
    return facts


def digest():
    return hashlib.sha256(LEASE_FILE.read_bytes()).hexdigest()


def main():
    phase, = [part.split("=", 1)[1] for part in Path("/proc/cmdline").read_text().split()
              if part.startswith("loimi.lan_cold_boot=")]
    require(phase in {"write", "read"}, phase)
    boot_id = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    mounts = [entry.split(" - ", 1)[1].split()[:2]
              for entry in Path("/proc/self/mountinfo").read_text().splitlines()
              if entry.split()[4] == "/state"]
    require(mounts == [["ext4", "/dev/vda"]], mounts)
    reading = phase == "read"
    require(LEASE_FILE.is_file() == reading, f"unexpected lease-file presence on {phase}")
    before_start = digest() if reading else None
    with subprocess.Popen(["loimi", "serve", "--config", "/lan-cold-boot.toml"]) as server:
        try:
            wait_ready(server)
            dormant = api(LAN_API + "status")
            require(dormant["book_opened"] is False, dormant)
            started = api(LAN_API + "start", "POST")
            require(started["book_opened"] is True and started["restored"] == int(reading), started)
            # No DHCP client has run in this boot when we read the lease book.
            prior = lease_book(int(reading))
            ack = exchange()
            binding = lease_book(1)
            stopped = api(LAN_API + "stop", "POST")
            require(stopped["book_opened"] is False, stopped)
        finally:
            server.terminate()
            try:
                require(server.wait(timeout=8) == 0, "Loimi did not exit cleanly")
            except subprocess.TimeoutExpired:
                server.kill()
                raise
    print(MARKER + json.dumps({"phase": phase, "boot_id": boot_id, "filesystem": mounts[0][0],
                               "before_start_sha256": before_start, "stopped_sha256": digest(),
                               "restored": started["restored"], "before_exchange": prior,
                               "after_exchange": binding, "ack": ack}), flush=True)


main()
'''


def build_initramfs(binary, output, scratch):
    empty_repo = scratch / "empty-repo"
    empty_repo.mkdir()
    subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(empty_repo),
                    "--output", str(scratch / "base.img"), "--keep-rootfs",
                    "--init-c", str(HARNESS / "poweroff.c")], check=True, timeout=90)
    rootfs = scratch / "rootfs"
    extras = [Path(shutil.which(name)) for name in ("mount", "umount", "ip", "insmod")]
    shutil.copy2(binary, scratch / "loimi")
    copy_extras(rootfs, [*extras, scratch / "loimi"], load_vm_builder())
    include_modules(rootfs)
    # Reuse the cold-boot block/filesystem closure, then add veth for the LAN.
    deps = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "veth"],
                                   text=True, timeout=10)
    with (rootfs / "cold-boot-modules").open("a", encoding="utf-8") as manifest:
        for line in deps.splitlines():
            if line.startswith("insmod "):
                path = Path(line.split()[1])
                dest = rootfs / "cold-modules" / path.name
                if not dest.exists():
                    shutil.copy2(path, dest)
                    manifest.write(f"/cold-modules/{path.name}\n")
    for name, contents in (("init.sh", GUEST_INIT), ("lan-cold-boot.toml", CONFIG),
                           ("lan-cold-boot-guest.py", GUEST_CHECKS)):
        (rootfs / name).write_text(contents, encoding="utf-8")
    shutil.copy2(HARNESS / "roles/dhcp_client.py", rootfs / "dhcp_client.py")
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
                "-append", f"console=ttyS0 panic=1 loimi.lan_cold_boot={phase}",
            ], cwd=directory, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT,
               check=True, timeout=timeout)
        except subprocess.SubprocessError as error:
            raise RuntimeError(f"{phase} QEMU boot failed: {error}; see {log}") from None
    lines = log.read_text(errors="replace").splitlines()
    markers = [line.removeprefix(MARKER) for line in lines if line.startswith(MARKER)]
    results = [line for line in lines if line.startswith("LOIMI_VM_RESULT=")]
    if len(markers) != 1 or results != ["LOIMI_VM_RESULT=0"]:
        raise RuntimeError(f"{phase} guest checks or shutdown failed; see {log}")
    evidence = json.loads(markers[0])
    if (evidence["phase"] != phase or evidence["filesystem"] != "ext4"
            or evidence["restored"] != int(phase == "read")
            or uuid.UUID(evidence["boot_id"]).int == 0):
        raise RuntimeError(f"{phase} guest evidence did not match the contract; see {log}")
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path,
                        default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"),
                        help="image of the running kernel (for matching modules)")
    parser.add_argument("--output-dir", type=Path, help="new directory for disk, logs and summary")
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
        parser.error("/dev/kvm is not accessible; no software emulation fallback")
    for tool in ("qemu-system-x86_64", "mkfs.ext4", "modprobe", "mount", "umount", "ip", "insmod"):
        if not shutil.which(tool):
            parser.error(f"required host tool not found: {tool}")

    try:
        if args.output_dir:
            directory = args.output_dir.resolve()
            directory.mkdir(parents=True, exist_ok=False)
        else:
            parent = ROOT / "artifacts/product-lan-cold-boot"
            parent.mkdir(parents=True, exist_ok=True)
            directory = Path(tempfile.mkdtemp(prefix="run-", dir=parent))
        print(f"LAN cold boot evidence: {directory}", flush=True)
        disk = directory / STATE_DISK
        with disk.open("xb") as stream:
            stream.truncate(32 * 1024 * 1024)
        subprocess.run(["mkfs.ext4", "-q", "-F", str(disk)], check=True, timeout=15)
        with tempfile.TemporaryDirectory(prefix="build-", dir=directory) as temporary:
            scratch = Path(temporary)
            initramfs = scratch / "lan-cold-boot.img"
            build_initramfs(binary, initramfs, scratch)
            binary_sha256 = hashlib.sha256((scratch / "loimi").read_bytes()).hexdigest()
            qemu = shutil.which("qemu-system-x86_64")
            written = boot(qemu, directory, kernel, initramfs, "write", args.timeout_seconds)
            read = boot(qemu, directory, kernel, initramfs, "read", args.timeout_seconds)
        # seconds_remaining is sampled anew; the binding and original expiry must match.
        binding_keys = ("address", "client", "state", "hostname", "expires_at")
        original, recovered = written["after_exchange"], read["before_exchange"]
        if (written["boot_id"] == read["boot_id"] or written["before_exchange"] is not None
                or written["stopped_sha256"] != read["before_start_sha256"]
                or any(original[key] != recovered[key] for key in binding_keys)):
            raise RuntimeError("expected distinct boots and the same bound lease and disk contents before reacquisition")
        summary = {"status": "passed", "accelerator": "kvm", "scope": "DHCPv4 binding recovery",
                   "state_disk": disk.name, "binary_sha256": binary_sha256,
                   "boots": [written, read]}
        (directory / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(summary))
        return 0
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"LAN cold boot failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
