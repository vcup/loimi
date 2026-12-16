#!/usr/bin/env python3
"""Power-cut after offline subscription revocation and restore the original config."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

import cache_cold_boot as cache
import cold_boot as cold

OFFLINE = cache.wan.MANAGEMENT.split("mime, html")[0] + r"""
import hashlib, subprocess, time
from pathlib import Path

directory = Path("/state/network.toml.subscriptions")
if phase == "restore":
    assert not list(directory.glob("*.snapshot")), "snapshot survived power cut"
else:
    snapshot, = directory.glob("*.snapshot")
    assert hashlib.sha256(snapshot.read_bytes()).hexdigest() == digest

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
        (root / "peer.py").write_text(cache.PEER)

        def boot(config, probe, online):
            (root / "cache.kdl").write_text(config)
            (root / "probe.py").write_text(probe)
            cold.pack(root, image)
            return cache.boot(work, online, args.kernel.resolve())

        first = boot(cache.CONFIG, "reject = False\n" + cache.PROBE, True)
        boots = {first["boot"]}
        for step, config in ((phase, revoked), ("restore", cache.CONFIG)):
            probe = f"phase = {step!r}\ndigest = {first['digest']!r}\n" + OFFLINE
            result = boot(config, probe, False)
            if result["phase"] != step or result["boot"] in boots:
                raise RuntimeError(result)
            boots.add(result["boot"])
        print("CACHE_REVOKED_BOOT_OK", phase)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    scenario(args, "replace", cache.CONFIG.replace("/private", "/replacement"))
    scenario(args, "delete", cache.CONFIG.split("proxy {")[0] + 'proxy { default "direct"; }\n')


if __name__ == "__main__":
    main()
