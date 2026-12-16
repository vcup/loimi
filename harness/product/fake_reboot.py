#!/usr/bin/env python3
"""Verify offline Fake IP reservations survive abrupt KVM power loss."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path


import cache_cold_boot as cache
import cold_boot as cold
import fake_proxy
import wan_smoke as wan

CONFIG = fake_proxy.CONFIG.replace("/tmp/network.toml", "/state/network.toml")

PROBE = fake_proxy.PROBE.split("fake = resolve")[0] + r"""
import json, subprocess, time
from pathlib import Path

# Reuse the cache harness phase flag and serial framing. Both boots are offline.
first = "cache.write=1" in Path("/proc/cmdline").read_text().split()
boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
peer = subprocess.Popen(["ip", "netns", "exec", "router", "python3", "/peer.py"])
server = subprocess.Popen(["loimi", "serve", "--config", "/fake.kdl", "--start-lan"])
import os
with open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
names = ["origin.test", f"boot{int(first)}-1.test", f"boot{int(first)}-2.test"]
for _ in range(150):
    assert server.poll() is None
    try:
        addresses = [resolve(names[0])]
        break
    except ConnectionRefusedError:
        time.sleep(.1)
else:
    raise RuntimeError("LAN DNS unavailable")
addresses.extend(resolve(name) for name in names[1:])
assert len(set(addresses)) == len(names) and all(a.startswith("198.18.0.") for a in addresses)
roundtrip = False
if not first:
    assert [resolve(name) for name in names] == addresses, "unstable Fake IP lease"
    assert resolve("bypass.test") == "10.13.0.200", "filter lost after reboot"
    # The same name is authorized again, but its pre-crash address is not.
    old = (Path("/old-address").read_text(), 9090)
    assert old[0] not in addresses
    try:
        with socket.create_connection(old, timeout=2) as conn:
            conn.sendall(b"old")
            assert conn.recv(1) == b"", "stale TCP mapping replied"
    except (ConnectionRefusedError, ConnectionResetError, BrokenPipeError):
        pass
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(1)
        udp.sendto(b"old", old)
        try:
            reply = udp.recvfrom(4096)
        except TimeoutError:
            pass
        else:
            raise AssertionError(("stale UDP mapping replied", reply))
    fake = addresses[0]
    with socket.create_connection((fake, 9090), timeout=5) as conn:
        conn.sendall(b"tcp")
        assert conn.makefile("rb").read(10) == b"origin-tcp"
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(5)
        udp.sendto(b"udp", (fake, 9090))
        assert udp.recvfrom(4096) == (b"origin-udp", (fake, 9090))
    assert peer.wait(timeout=5) == 0
    roundtrip = True
print("CACHE=" + json.dumps(dict(boot=boot, online=first, addresses=addresses,
                                names=names, roundtrip=roundtrip)), flush=True)
server.wait()
raise RuntimeError("unexpected Loimi exit")
"""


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
        cold.build_initramfs(args.binary.resolve(), image, work, ("veth",))
        root = work / "rootfs"
        topology = wan.INIT.split("mkdir -p /var/run", 1)[1].split("ip netns exec router", 1)[0]
        init = cache.INIT.split("ip link set lo up", 1)[0] + "mkdir -p /var/run" + topology
        (root / "init.sh").write_text(init + """
ip -n client addr add 10.14.0.100/24 dev eth1
ip -n client route add default via 10.14.0.1
python3 /probe.py
""")
        (root / "peer.py").write_text(fake_proxy.PEER.replace(
            'name if name in ("origin.test", "bypass.test") else "missing.invalid"', "name"))
        (root / "fake.kdl").write_text(CONFIG)
        (root / "probe.py").write_text(PROBE)
        (root / "dns_server.py").write_bytes((Path(__file__).parent / "roles/dns_server.py").read_bytes())
        cold.pack(root, image)
        first = cache.boot(work, True, args.kernel.resolve())
        (root / "old-address").write_text(first["addresses"][0])
        cold.pack(root, image)
        second = cache.boot(work, False, args.kernel.resolve())
        if first["boot"] == second["boot"] or set(first["addresses"]).intersection(second["addresses"]):
            raise RuntimeError("expected distinct boots with disjoint Fake IP allocations")
        print("FAKE_REBOOT_OK")


if __name__ == "__main__":
    main()
