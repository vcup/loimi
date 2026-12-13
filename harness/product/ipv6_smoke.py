#!/usr/bin/env python3
"""Offline KVM dual-stack WAN: RA, DHCPv6 IA_NA/PD, LAN SLAAC and forwarding."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack

from wan_smoke import CONFIG, check_guest_runtime

CONFIG = CONFIG.replace("[wan]", "[wan]\nipv6 = true")

INIT = """#!/bin/sh
set -eu
ip() { command ip -color=never "$@"; }
while read -r module; do insmod "$module"; done < /modules.list
mkdir -p /var/run
ip link set lo up
for ns in client router; do
    ip netns add "$ns"
    ip -n "$ns" link set lo up
done
ip link add lan0 type veth peer name eth1 netns client
ip addr add 10.14.0.1/24 dev lan0
ip link set lan0 up
ip route add 255.255.255.255/32 dev lan0
ip -n client link set eth1 address 02:00:00:00:14:64 up
ip link add wan0 type veth peer name edge netns router
ip link set wan0 up
ip -n router addr add 192.0.2.1/24 dev edge
ip -n router link set edge up
if ip -n router route get 10.14.0.100; then exit 1; fi
ip -n router addr add 10.13.0.200/32 dev lo
ip -n router -6 addr add 2001:db8:1::1/64 dev edge nodad
ip -n router -6 addr add 2001:db8:ffff::1/128 dev lo
ip netns exec router python3 -u /isp.py &
isp=$!
sleep 2
kill -0 "$isp"
test -z "$(ip -n client -6 addr show scope global)"
loimi serve --config /wan.toml --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
i=0
while [ "$i" -lt 25 ]; do
    i=$((i+1))
    kill -0 "$isp"
    if test -f /renewed &&
       ip -6 route show default | grep -q "dev wan0.*proto ra" &&
       ip -6 addr show dev wan0 scope global -tentative | grep -q "2001:db8:1:.*/64" &&
       ip -n client -6 addr show dev eth1 scope global -tentative | grep -q "2001:db8:100:"; then break; fi
    sleep 1
done
ip -6 addr show dev wan0
ip -6 addr show dev lan0
ip -6 route show
ip -n client -6 addr show
ip -n client -6 route show
ip -6 route show default | grep "dev wan0.*proto ra"
ip -6 addr show dev wan0 scope global -tentative | grep "2001:db8:1:.*/64"
ip -6 addr show dev wan0 scope global -tentative | grep "2001:db8:1::123/128.*proto 0xba"
ip -6 addr show dev lan0 scope global -tentative | grep "2001:db8:100::1/64.*proto 0xba"
ip -n client -6 route show default | grep "dev eth1.*proto ra"
test -f /renewed
ip netns exec client python3 /client.py 100
echo renumber > /renumber
i=0
until ip -n client -6 addr show dev eth1 -tentative | grep "2001:db8:200:"; do
    i=$((i+1)); test "$i" -lt 15; sleep 1
done
ip -6 addr show dev lan0 | grep "2001:db8:200::1/64.*proto 0xba"
ip -6 addr show dev wan0 | grep "2001:db8:1::456/128.*proto 0xba"
if ip -6 addr show | grep -E "2001:db8:(100::1/64|1::123/128)"; then exit 1; fi
ip netns exec client python3 /client.py 200
ip -6 addr add fd00:1::9/128 dev wan0 nodad
ip -6 addr add fd00:2::9/128 dev lan0 nodad
check_external() {
    ip -6 addr show dev wan0 | grep fd00:1::9/128
    ip -6 addr show dev lan0 | grep fd00:2::9/128
}
# Let both router and DHCPv6 lifetimes expire without a withdrawal reply.
echo silent > /silent
i=0
while ip -6 route show default | grep -q wan0 ||
      ip -n client -6 route show default | grep -q eth1 ||
      ip -6 addr show | grep -E "proto 0xba|2001:db8:200::1/64|2001:db8:1::456/128" ||
      ip -6 route show dev lan0 | grep -q 2001:db8:200: ||
      ip -n client -6 addr show dev eth1 | grep -q 2001:db8:200:; do
    i=$((i+1)); test "$i" -lt 24; sleep 1
done
kill -0 "$isp"
check_external
echo PD_EXPIRED_OK
echo resume > /resume
i=0
until ip -6 route show default | grep -q "dev wan0.*proto ra" &&
      ip -6 addr show dev wan0 -tentative | grep -q "2001:db8:1::456/128.*proto 0xba" &&
      ip -6 addr show dev lan0 -tentative | grep -q "2001:db8:200::1/64.*proto 0xba" &&
      ip -n client -6 route show default | grep -q "dev eth1.*proto ra" &&
      ip -n client -6 addr show dev eth1 -tentative | grep -q 2001:db8:200:; do
    i=$((i+1)); test "$i" -lt 20; sleep 1
done
check_external
ip netns exec client python3 /client.py 200
echo PD_RECOVERED_OK
echo withdraw > /withdraw
i=0
while ip -6 addr show | grep -q "proto 0xba" || ip -n client -6 route show default | grep -q eth1; do
    i=$((i+1)); test "$i" -lt 12; sleep 1
done
kill -0 "$isp"
ip -6 addr show dev wan0 | grep "2001:db8:1:.*/64"
check_external
echo WITHDRAW_OK
kill "$pid"
wait "$pid"
check_external
for dev in lan0 wan0; do
    for direction in ingress egress; do
        filters=$(tc filter show dev "$dev" "$direction")
        test -z "$filters"
    done
done
echo DUAL_STACK_OK
"""

ISP = r"""import socket as s
import os
import struct
import select
import subprocess
import time

def option(code, data):
    return struct.pack("!HH", code, len(data)) + data

def options(data):
    while data:
        code, size = struct.unpack_from("!HH", data)
        yield code, data[4:4+size]
        data = data[4+size:]

def addr(text):
    return s.inet_pton(s.AF_INET6, text)

index = s.if_nametoindex("edge")
ra = s.socket(s.AF_INET6, s.SOCK_RAW, s.IPPROTO_ICMPV6)
ra.setsockopt(s.IPPROTO_IPV6, s.IPV6_MULTICAST_HOPS, 255)
advert = struct.pack("!BBHBBHII", 134, 0, 0, 64, 128, 12, 0, 0)
advert += struct.pack("!BBBBIII16s", 3, 4, 64, 192, 300, 240, 0, addr("2001:db8:1::"))
dhcp = s.socket(s.AF_INET6, s.SOCK_DGRAM)
dhcp.bind(("::", 547))
dhcp.setsockopt(s.IPPROTO_IPV6, s.IPV6_JOIN_GROUP, addr("ff02::1:2") + struct.pack("I", index))
server = bytes.fromhex("00030001020000000001")
echo = []
for family, host in [(s.AF_INET, "10.13.0.200"), (s.AF_INET6, "2001:db8:ffff::1")]:
    sock = s.socket(family, s.SOCK_DGRAM)
    sock.bind((host, 8000))
    echo.append(sock)
next_ra = 0
while True:
    if os.path.exists("/silent") and not os.path.exists("/resume"):
        time.sleep(0.2)
        continue
    if time.monotonic() >= next_ra:
        ra.sendto(advert, ("ff02::1", 0, 0, index))
        next_ra = time.monotonic() + 3
    for sock in select.select([dhcp, *echo], [], [], 1)[0]:
        data, peer = sock.recvfrom(4096)
        if sock != dhcp:
            print("upstream source", peer)
            if sock.family == s.AF_INET6 and data.startswith(b"check "):
                port = int(data.split()[1])
                sock.sendto(b"unsolicited", (peer[0], port))
                sock.sendto(f"sent {port}".encode(), peer)
                continue
            sock.sendto(peer[0].encode(), peer)
            continue
        kind = data[0]
        if kind not in (1, 3, 5):
            continue
        opts = dict(options(data[4:]))
        print("DHCPv6", kind, peer, list(opts))
        assert kind == 1 or opts[2] == server
        response = bytes([2 if kind == 1 else 7]) + data[1:4]
        response += option(1, opts[1]) + option(2, server)
        timers = struct.pack("!II", 5, 10)
        renumber = os.path.exists("/renumber")
        withdraw = os.path.exists("/withdraw")
        if withdraw and kind != 5:
            continue
        network = "2001:db8:200::" if renumber else "2001:db8:100::"
        address = "2001:db8:1::456" if renumber else "2001:db8:1::123"
        lifetime = bytes(8) if withdraw else struct.pack("!II", 11, 14)
        prefix = lifetime + bytes([56]) + addr(network)
        response += option(25, opts[25][:4] + timers + option(26, prefix))
        response += option(3, opts[3][:4] + timers + option(5, addr(address) + lifetime))
        if kind in (3, 5) and not withdraw:
            # Only the delegated IPv6 network is routed back to the requesting router.
            subprocess.run(["ip", "-6", "route", "replace", network + "/56",
                            "via", peer[0], "dev", "edge"], check=True)
        dhcp.sendto(response, peer)
        if kind == 5:
            open("/renewed", "w").close()
"""

CLIENT = r"""import socket
import sys
for family, host in [(socket.AF_INET6, "2001:db8:ffff::1"), (socket.AF_INET, "10.13.0.200")]:
    with socket.socket(family, socket.SOCK_DGRAM) as sock:
        sock.settimeout(4)
        sock.connect((host, 8000))
        source = sock.getsockname()[0]
        sock.send(b"peer address")
        observed = sock.recv(128).decode()
        print(host, source, observed)
        if family == socket.AF_INET6:
            assert source.startswith(f"2001:db8:{sys.argv[1]}:") and observed == source
            # Keep a fresh LAN port open before the ISP sends to it. Then
            # prove the same tuple works once the LAN initiates traffic.
            with socket.socket(family, socket.SOCK_DGRAM) as listener:
                listener.bind((source, 0))
                port = listener.getsockname()[1]
                sock.send(f"check {port}".encode())
                assert sock.recv(128).decode() == f"sent {port}"
                listener.settimeout(0.5)
                try:
                    packet = listener.recvfrom(128)
                except socket.timeout:
                    pass
                else:
                    raise AssertionError(f"unsolicited IPv6 delivered: {packet}")
                listener.settimeout(4)
                listener.sendto(b"peer address", (host, 8000))
                reply, peer = listener.recvfrom(128)
                assert peer[:2] == (host, 8000) and reply.decode() == source
                print("IPV6_INBOUND_OK", source, port)
        else:
            assert source.startswith("10.14.0.") and observed == "192.0.2.2"
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        work = Path(tmp)
        empty = work / "empty"
        empty.mkdir()
        image = work / "ipv6.img"
        subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(empty),
                        "--output", str(work / "base.img"), "--keep-rootfs",
                        "--init-c", str(HARNESS / "poweroff.c")], check=True, timeout=90)
        root = work / "rootfs"
        shutil.copy2(args.binary, work / "loimi")
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount", "grep", "tc")]
        copy_extras(root, [*extras, work / "loimi"], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth", "sch_ingress", "cls_bpf"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        shutil.copy2(HARNESS / "roles/dhcp_client.py", root / "dhcp_client.py")
        for name, content in (("init.sh", INIT), ("wan.toml", CONFIG), ("isp.py", ISP), ("client.py", CLIENT)):
            (root / name).write_text(content)
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=100, check=True, text=True)
        lines = result.stdout.splitlines()
        print("\n".join(lines[-85:]))
        if not {"DUAL_STACK_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("Dual-stack validation failed")


if __name__ == "__main__":
    main()
