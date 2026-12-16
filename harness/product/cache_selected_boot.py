#!/usr/bin/env python3
"""Recover a manual subscription choice after power loss and verify LAN egress."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

import cache_cold_boot as cache
import cold_boot as cold
import cache_revoked_boot as selection
import wan_smoke as wan


ROUTER = r"""
import select, socket
from pathlib import Path
with socket.create_server(("192.0.2.1", 3128)) as relay, socket.create_server(("192.0.2.1", 3129)) as backup:
    Path("/tmp/router-ready").touch()
    assert select.select([relay, backup], [], [], 10)[0] == [backup]
    conn, source = backup.accept()
    assert source[0] == "192.0.2.2", source
    with conn, conn.makefile("rb") as reader:
        assert reader.readline().startswith(b"CONNECT 10.13.0.200:9090 ")
        while reader.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert reader.read(4) == b"ping"
        conn.sendall(b"backup")
    assert not select.select([relay, backup], [], [], .2)[0]
"""

OFFLINE = cache.PROBE.split('    assert b"private"')[0] + r"""
    if feed["state"] != "stale":
        continue
    assert feed["cached"] and feed["last_error"] == "download", feed
    assert status["running"] and status["nodes"] == feed["nodes"] == 2
    group, = json.loads(get("/api/v1/proxy/groups", 200, True)[1])["groups"]
    assert group["selected"] == "backup", group
    import os, socket
    router = subprocess.Popen(["ip", "netns", "exec", "router", "python3", "/router.py"])
    while not Path("/tmp/router-ready").exists():
        assert router.poll() is None
        time.sleep(.02)
    with open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as conn:
        conn.sendall(b"ping")
        assert conn.makefile("rb").read(6) == b"backup"
    assert router.wait(timeout=5) == 0
    print("CACHE=" + json.dumps(dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                    online=False, state=feed["state"], selected=group["selected"],
                                    egress="backup")), flush=True)
    server.wait()
    raise RuntimeError("unexpected Loimi exit")
raise RuntimeError("offline subscription status timed out")
"""

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=cold.ROOT / "target") as tmp:
        work = Path(tmp)
        with (work / "state.raw").open("xb") as disk:
            disk.truncate(32 << 20)
        subprocess.run(["mkfs.ext4", "-q", "state.raw"], cwd=work, check=True, timeout=15)
        image = work / "guest.img"
        cold.build_initramfs(args.binary.resolve(), image, work, ("veth",))
        root = work / "rootfs"
        topology = wan.INIT.split("mkdir -p /var/run", 1)[1].split("ip netns exec router", 1)[0]
        init = cache.INIT.split("ip link set lo up", 1)[0] + "mkdir -p /var/run" + topology
        (root / "init.sh").write_text(init + """
ip -n client addr add 10.14.0.100/24 dev eth1
ip -n client route add default via 10.14.0.1
python3 /probe.py
""")
        (root / "peer.py").write_text(selection.PEER.replace("server: 127.0.0.1", "server: 192.0.2.1"))
        (root / "router.py").write_text(ROUTER)
        (root / "cache.kdl").write_text(selection.CONFIG)
        (root / "probe.py").write_text("republish = False\n" + selection.ONLINE)
        cold.pack(root, image)
        first = cache.boot(work, True, args.kernel.resolve())
        (root / "probe.py").write_text(OFFLINE)
        cold.pack(root, image)
        second = cache.boot(work, False, args.kernel.resolve())
        if first["boot"] == second["boot"]:
            raise RuntimeError("expected distinct boots")
        print("CACHE_SELECTED_BOOT_OK")


if __name__ == "__main__":
    main()
