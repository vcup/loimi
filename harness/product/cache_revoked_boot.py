#!/usr/bin/env python3
"""Power-cut after offline subscription revocation and restore the original config."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

import cache_cold_boot as cache
import cold_boot as cold

CONFIG = cache.CONFIG.replace("interval-secs 2", 'interval-secs 3600; policy "group:edge"')
PROFILE = b"""proxies:
  - {name: relay, type: http, server: 127.0.0.1, port: 3128}
  - {name: backup, type: http, server: 127.0.0.1, port: 3129}
proxy-groups:
  - {name: edge, type: select, proxies: [relay, backup]}
"""
PEER = cache.PEER.split("            if Path")[0] + f"            body = {PROFILE!r}\n" + r"""
            conn.sendall(f"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body)
"""

ONLINE = cache.PROBE.split('    assert b"private"')[0] + r"""
    if not feed["cached"] or feed["state"] != "ready":
        continue
    assert feed["nodes"] == 2
    def group():
        row, = json.loads(get("/api/v1/proxy/groups", 200, True)[1])["groups"]
        return row
    before = group()
    assert before["selected"] == "relay"
    if republish:
        print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                         online=True, selected=before["selected"])), flush=True)
        server.wait()
        raise RuntimeError("unexpected Loimi exit")
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    change = dict(subscription="feed", group="edge", member="backup", expected_revision=before["revision"])
    conn.request("POST", "/api/v1/proxy/groups/select", json.dumps(change),
                 {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
    response = conn.getresponse()
    assert response.status == 200, response.status
    response.read()
    conn.close()
    assert group()["selected"] == "backup"
    directory = Path("/state/network.toml.subscriptions")
    digests = sorted(hashlib.sha256(p.read_bytes()).hexdigest() for p in directory.glob("*.snapshot"))
    assert len(set(digests)) == 2
    print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                     online=True, digest=digests)), flush=True)
    server.wait()
    raise RuntimeError("unexpected Loimi exit")
raise RuntimeError("selection did not persist")
"""

OFFLINE = cache.wan.MANAGEMENT.split("mime, html")[0] + r"""
import hashlib, subprocess, time
from pathlib import Path

directory = Path("/state/network.toml.subscriptions")
if phase == "restore":
    assert not list(directory.glob("*.snapshot")), "snapshot survived power cut"
else:
    assert sorted(hashlib.sha256(p.read_bytes()).hexdigest() for p in directory.glob("*.snapshot")) == digest

server = subprocess.Popen(["loimi", "serve", "--config", "/cache.kdl", "--start-lan"])
for _ in range(150):
    time.sleep(.1)
    assert server.poll() is None
    try:
        _, raw = get("/api/v1/proxy/status", 200, True)
    except ConnectionRefusedError:
        continue
    status = json.loads(raw)
    assert status["nodes"] == 0 and b"private" not in raw, status
    if phase == "delete":
        assert status["subscriptions"] == []
    else:
        feed, = status["subscriptions"]
        assert feed["name"] == "feed" and not feed["cached"] and feed["nodes"] == 0, feed
        if feed["state"] != "failed":
            continue
        assert feed["last_error"] == "download" and status["running"], status
    if list(directory.glob("*.snapshot")):
        continue
    print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                     online=False, phase=phase, nodes=status["nodes"])), flush=True)
    server.wait()
    raise RuntimeError("unexpected Loimi exit")
raise RuntimeError(f"{phase}: cleanup or offline status timed out")
"""


def scenario(args, phase, revoked):
    with tempfile.TemporaryDirectory(dir=cold.ROOT / "target") as tmp:
        work = Path(tmp)
        with (work / "state.raw").open("xb") as disk:
            disk.truncate(32 << 20)
        subprocess.run(["mkfs.ext4", "-q", "state.raw"], cwd=work, check=True, timeout=15)
        image = work / "guest.img"
        cold.build_initramfs(args.binary.resolve(), image, work)
        root = work / "rootfs"
        (root / "init.sh").write_text(cache.INIT)
        (root / "peer.py").write_text(PEER)

        def boot(config, probe, online):
            (root / "cache.kdl").write_text(config)
            (root / "probe.py").write_text(probe)
            cold.pack(root, image)
            return cache.boot(work, online, args.kernel.resolve())

        first = boot(CONFIG, "republish = False\n" + ONLINE, True)
        boots = {first["boot"]}
        for step, config in ((phase, revoked), ("restore", CONFIG)):
            probe = f"phase = {step!r}\ndigest = {first['digest']!r}\n" + OFFLINE
            result = boot(config, probe, False)
            if result["phase"] != step or result["boot"] in boots:
                raise RuntimeError(result)
            boots.add(result["boot"])
        last = boot(CONFIG, "republish = True\n" + ONLINE, True)
        if last["boot"] in boots or last["selected"] != "relay":
            raise RuntimeError(last)
        print("CACHE_REVOKED_BOOT_OK", phase)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    scenario(args, "replace", CONFIG.replace("/private", "/replacement"))
    scenario(args, "delete", CONFIG.split("proxy {")[0] + 'proxy { default "direct"; }\n')


if __name__ == "__main__":
    main()
