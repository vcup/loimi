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

import cold_boot as cold
import wan_smoke as wan

CONFIG = wan.CONFIG.replace("/tmp/network.toml", "/state/network.toml") + """proxy {
    subscription "feed" { url "http://127.0.0.1:8088/private"; interval-secs 2; }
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

PEER = r"""
import json, socket
from pathlib import Path
with socket.create_server(("127.0.0.1", 8088)) as listener:
    Path("/tmp/listening").touch()
    while True:
        with listener.accept()[0] as conn, conn.makefile("rb") as request:
            assert request.readline().startswith(b"GET /private ")
            while request.readline() not in (b"", b"\r\n"):
                pass
            if Path("/tmp/reject").exists():
                status, body = "429 Too Many Requests", b"private-error"
            else:
                status = "200 OK"
                body = json.dumps([dict(name="relay", protocol="http", host="127.0.0.1", port=3128)]).encode()
            conn.sendall(f"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body)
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
baseline = None
for _ in range(150):
    time.sleep(.1)
    assert server.poll() is None
    try:
        _, raw = get("/api/v1/proxy/status", 200, True)
    except ConnectionRefusedError:
        continue
    status = json.loads(raw)
    feed, = status["subscriptions"]
    assert b"private" not in raw
    if online and baseline is None and feed["state"] == "ready" and feed["cached"]:
        assert feed["last_http_status"] is None
        baseline = next(Path("/state/network.toml.subscriptions").glob("*.snapshot")).read_bytes()
        if reject:
            Path("/tmp/reject").touch()
    expected = ("ready", None) if online and not reject else ("stale", "download")
    if (feed["state"], feed["last_error"]) != expected:
        continue
    assert status["running"] and status["nodes"] == feed["nodes"] == 1
    assert feed["cached"] and feed["name"] == "feed" and feed["fetched_at"] > 0
    snapshot, = Path("/state/network.toml.subscriptions").glob("*.snapshot")
    data = snapshot.read_bytes()
    assert data and (not online or data == baseline)
    assert feed["last_http_status"] == (429 if online and reject else None)
    assert feed["content_revision"] == feed["persisted_revision"] == 1
    print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                   online=online, http=feed["last_http_status"], digest=hashlib.sha256(data).hexdigest(),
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
    for reject in (False, True):
        scenario(args, reject)


def scenario(args, reject):
    with tempfile.TemporaryDirectory(dir=cold.ROOT / "target") as tmp:
        work = Path(tmp)
        with (work / "state.raw").open("xb") as disk:
            disk.truncate(32 << 20)
        subprocess.run(["mkfs.ext4", "-q", "state.raw"], cwd=work, check=True, timeout=15)
        image = work / "guest.img"
        cold.build_initramfs(args.binary.resolve(), image, work)
        root = work / "rootfs"
        for name, script in (("init.sh", INIT), ("cache.kdl", CONFIG if reject else CONFIG.replace("interval-secs 2", "interval-secs 60")), ("peer.py", PEER),
                             ("probe.py", f"reject = {reject!r}\n" + PROBE)):
            (root / name).write_text(script)
        cold.pack(root, image)
        first = boot(work, True, args.kernel.resolve())
        second = boot(work, False, args.kernel.resolve())
        if first["boot"] == second["boot"] or any(first[k] != second[k] for k in ("digest", "fetched")):
            raise RuntimeError("expected different boots and identical subscription snapshots")
        print("CACHE_COLD_BOOT_RECOVERED")


if __name__ == "__main__":
    main()
