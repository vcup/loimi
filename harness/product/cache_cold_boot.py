#!/usr/bin/env python3
"""Cut KVM power after subscription persistence, then boot offline on the same ext4 disk."""
import argparse
import json
import os
import signal
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

import cache_failure
import cold_boot as cold
import wan_smoke as wan

CONFIG = wan.CONFIG.replace("/tmp/network.toml", "/state/network.toml") + """proxy {
    subscription "feed" { url "http://127.0.0.1:8088/private"; interval-secs 60; }
    default "group:feed"
}
"""

INIT = """#!/bin/sh
set -eu
while read -r module; do insmod "$module"; done < /cold-boot-modules
mkdir /state
mount -t ext4 /dev/vda /state
ip link set lo up
ip link add lan0 type dummy
ip addr add 10.14.0.1/24 dev lan0
ip link set lan0 up
ip link add wan0 type dummy
ip link set wan0 up
python3 /probe.py
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import hashlib, subprocess, time
from pathlib import Path

online = "cache.write=1" in Path("/proc/cmdline").read_text().split()
if online:
    subprocess.Popen(["python3", "/peer.py"])
    while not Path("/tmp/listening").exists():
        time.sleep(.02)
server = subprocess.Popen(["loimi", "serve", "--config", "/cache.kdl", "--start-lan"])
for _ in range(150):
    time.sleep(.1)
    assert server.poll() is None
    try:
        _, raw = get("/api/v1/proxy/status", 200, True)
    except ConnectionRefusedError:
        continue
    status = json.loads(raw)
    feed, = status["subscriptions"]
    if (feed["state"], feed["last_error"]) != (("ready", None) if online else ("stale", "download")):
        continue
    assert status["running"] and status["nodes"] == feed["nodes"] == 1
    assert feed["cached"] and feed["name"] == "feed" and feed["fetched_at"] > 0
    snapshot, = Path("/state/network.toml.subscriptions").glob("*.snapshot")
    data = snapshot.read_bytes()
    assert data
    print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                   online=online, digest=hashlib.sha256(data).hexdigest(),
                                   fetched=feed["fetched_at"], state=feed["state"])), flush=True)
    server.wait()  # Keep the disk mounted and Loimi running until SIGKILL.
    raise RuntimeError("unexpected Loimi exit")
raise RuntimeError("subscription did not reach expected state")
"""


def boot(work, online, kernel):
    command = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
               "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
               "-nic", "none", "-no-reboot", "-kernel", str(kernel),
               "-initrd", "guest.img", "-drive", "file=state.raw,format=raw,if=virtio,cache=none",
               "-append", f"console=ttyS0 panic=1 cache.write={int(online)}"]
    log = work / "serial.log"
    with log.open("wb") as out, subprocess.Popen(command, cwd=work, stdin=subprocess.DEVNULL,
                                                 stdout=out, stderr=subprocess.STDOUT) as vm:
        try:
            deadline = time.monotonic() + 60
            while vm.poll() is None and time.monotonic() < deadline:
                text = log.read_text(errors="replace")
                for line in text.split("\n")[:-1]:
                    if line.startswith("CACHE="):
                        vm.kill()
                        if vm.wait(timeout=10) != -signal.SIGKILL:
                            raise RuntimeError("unexpected QEMU exit")
                        result = json.loads(line[6:])
                        if result["online"] != online or not uuid.UUID(result["boot"]).int:
                            raise RuntimeError(result)
                        print(result, flush=True)
                        return result
                time.sleep(.03)
            raise RuntimeError(log.read_text(errors="replace")[-3000:])
        finally:
            if vm.poll() is None:
                vm.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=cold.ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=cold.ROOT / "target") as tmp:
        work = Path(tmp)
        with (work / "state.raw").open("xb") as disk:
            disk.truncate(32 << 20)
        subprocess.run(["mkfs.ext4", "-q", "state.raw"], cwd=work, check=True, timeout=15)
        image = work / "guest.img"
        cold.build_initramfs(args.binary.resolve(), image, work)
        root = work / "rootfs"
        peer = cache_failure.PEER.replace("192.0.2.1", "127.0.0.1").replace(
            "while True:", 'open("/tmp/listening", "w").close()\nwhile True:')
        for name, script in (("init.sh", INIT), ("cache.kdl", CONFIG), ("peer.py", peer),
                             ("probe.py", PROBE)):
            (root / name).write_text(script)
        cold.pack(root, image)
        first = boot(work, True, args.kernel.resolve())
        second = boot(work, False, args.kernel.resolve())
        if first["boot"] == second["boot"] or any(first[k] != second[k] for k in ("digest", "fetched")):
            raise RuntimeError("expected different boots and identical subscription snapshots")
        print("CACHE_COLD_BOOT_RECOVERED")


if __name__ == "__main__":
    main()
