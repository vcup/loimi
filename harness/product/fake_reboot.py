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

CONFIG = fake_proxy.CONFIG.replace("/tmp/network.toml", "/state/network.toml")

PROBE = fake_proxy.PROBE.split("fake = resolve")[0] + r"""
import json, subprocess, time
from pathlib import Path

# Reuse the cache harness phase flag and serial framing. Both boots are offline.
first = "cache.write=1" in Path("/proc/cmdline").read_text().split()
boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
import threading
upstream = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
upstream.bind(("10.13.0.200", 53))

def answer():
    while True:
        query, client = upstream.recvfrom(4096)
        dns.ZONE, _ = dns.decode_name(query, 12)
        upstream.sendto(dns.build_response(query), client)

threading.Thread(target=answer, daemon=True).start()
server = subprocess.Popen(["loimi", "serve", "--config", "/fake.kdl", "--start-lan"])
import os
with open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
names = [f"boot{int(first)}-{i}.test" for i in range(3)]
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
if not first:
    assert [resolve(name) for name in names] == addresses, "unstable Fake IP lease"
    assert resolve("bypass.test") == "10.13.0.200", "filter lost after reboot"
print("CACHE=" + json.dumps(dict(boot=boot, online=first, addresses=addresses, names=names)), flush=True)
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
        (root / "init.sh").write_text(cache.INIT.replace("ip link set lo up",
            "ip link set lo up\nip addr add 10.13.0.200/32 dev lo").replace(
            "ip link add lan0 type dummy",
            "mkdir -p /var/run\nip netns add client\nip link add lan0 type veth peer name eth1 netns client\n"
            "ip -n client addr add 10.14.0.100/24 dev eth1\nip -n client link set eth1 up"))
        (root / "fake.kdl").write_text(CONFIG)
        (root / "probe.py").write_text(PROBE)
        (root / "dns_server.py").write_bytes((Path(__file__).parent / "roles/dns_server.py").read_bytes())
        cold.pack(root, image)
        first = cache.boot(work, True, args.kernel.resolve())
        second = cache.boot(work, False, args.kernel.resolve())
        if first["boot"] == second["boot"] or set(first["addresses"]).intersection(second["addresses"]):
            raise RuntimeError("expected distinct boots with disjoint Fake IP allocations")
        print("FAKE_REBOOT_OK")


if __name__ == "__main__":
    main()
