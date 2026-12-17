#!/usr/bin/env python3
"""Offline KVM single-process multi-WAN carrier failover test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack


from wan_smoke import CONFIG, check_guest_runtime

INIT = """#!/bin/sh
set -eu
while read -r module; do insmod "$module"; done < /modules.list
mkdir -p /var/run
ip link set lo up
for ns in client; do
    ip netns add "$ns"
    ip -n "$ns" link set lo up
done
ip link add lan0 type veth peer name eth1 netns client
ip addr add 10.14.0.1/24 dev lan0
ip link set lan0 up
ip route add 255.255.255.255/32 dev lan0
ip -n client link set eth1 address 02:00:00:00:14:64 up

for i in 0 1; do
    ns=router$i
    ip netns add "$ns"
    ip -n "$ns" link set lo up
    ip link add wan$i type veth peer name edge netns "$ns"
    ip link set wan$i up
    ip -n "$ns" addr add 192.0.$((2+i)).1/24 dev edge
    ip -n "$ns" link set edge up
    ip -n "$ns" addr add 10.13.0.200/32 dev lo
    if ip -n "$ns" route get 10.14.0.100; then exit 1; fi
    ip netns exec "$ns" python3 -c 'import dns_server; dns_server.LISTEN="10.13.0.200"; dns_server.main()' &
    ip netns exec "$ns" python3 /peer.py "$i" &
done
check_clean() {
    test -z "$(ip route show default)"
    for dev in lan0 wan0 wan1; do
        for direction in ingress egress; do
            python3 /tcx.py "$dev" "$direction" 0
        done
    done
}
check_clean
external=@EXTERNAL@
for phase in control primary backup restored; do
    case "$phase" in
        backup) ip -n router0 link set edge down ;;
        restored) ip -n router0 link set edge up ;;
    esac
    if test "$external" = yes; then
        slot=$(python3 /policy.py "$phase")
        echo POLICY "$phase" "$slot"
        config=/wan$slot.kdl
    else
        slot=0
        if test "$phase" = backup; then slot=1; fi
        config=/multi.kdl
    fi
    if test "$phase" = control; then config=/control.kdl; fi
    if test "$external" = yes || test "$phase" = control || test "$phase" = primary; then
        loimi serve --config "$config" --start-lan &
        pid=$!
        ip -n client -4 addr flush dev eth1 scope global
        ip -n client -4 route flush dev eth1
        ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    fi
    python3 /await_route.py "$pid" "$slot"
    ip netns exec client python3 /probe.py "$phase" "$slot"
    kill -0 "$pid"
    echo VERIFIED "$phase" "$pid"
    if test "$external" = yes || test "$phase" = control || test "$phase" = restored; then
        kill "$pid"
        wait "$pid"
        check_clean
    fi
done
echo CLEAN_MULTI
"""

AWAIT_ROUTE = r"""
import os, subprocess, sys, time
pid, slot = map(int, sys.argv[1:])
deadline = time.monotonic() + 10
while True:
    os.kill(pid, 0)
    result = subprocess.run(["ip", "route", "get", "10.13.0.200"], capture_output=True, text=True)
    if result.returncode == 0 and f"via 192.0.{2+slot}.1 dev wan{slot} " in result.stdout:
        print(result.stdout.strip())
        break
    if time.monotonic() >= deadline:
        raise SystemExit(f"expected wan{slot}, got {result.stdout} {result.stderr}")
    time.sleep(0.1)
"""

POLICY = r"""
import json, subprocess, sys
links = []
for slot in range(2):
    with open(f"/sys/class/net/wan{slot}/carrier") as carrier:
        up = carrier.read().strip() == "1"
    links.append(dict(generation=1, weight=1, ipv4=up, ipv6=False, allowed=True,
                      remaining_bytes=512, roaming=False, allow_roaming=False))
rule = dict(source="10.14.0.0/24", target="10.13.0.200/32", primary=[0],
            fallback=[1], **{"class": "backup"})
request = dict(source="10.14.0.100", target="10.13.0.200", rules=[rule], links=links,
               flow={"new": {"ticket": 0}}, **{"class": "backup"})
decision = json.loads(subprocess.check_output(
    ["wan_lab", "--state-dir", "/tmp/policy", "policy"],
    input=json.dumps(request).encode(), timeout=5))
failed = sys.argv[1] == "backup"
assert decision == dict(decision="select", slot=int(failed), fallback=failed), decision
print(decision["slot"])
"""

PEER = r"""
import socket, sys
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.bind(("10.13.0.200", 9000))
while True:
    data, (host, port) = udp.recvfrom(512)
    print("PEER", sys.argv[1], data.decode(), host, port, flush=True)
    try:
        udp.sendto(data + f" {sys.argv[1]} {host} {port}".encode(), (host, port))
    except OSError as error:
        if data != b"control" or error.errno != 101 or host != "10.14.0.100":
            raise
        print("NO_RETURN_ROUTE", flush=True)
"""

PROBE = r"""
import http.client
import json
import socket
import sys

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns:
    dns.settimeout(4)
    dns.connect(("10.14.0.1", 53))
    dns.send(bytes.fromhex("abcd01000001000000000000") + b"\x05loimi\x04test\x00\x00\x01\x00\x01")
    reply = dns.recv(512)
    assert reply[:4] == bytes.fromhex("abcd8180") and reply[6:8] == b"\x00\x01", reply
    address = socket.inet_ntoa(reply[-4:])
    assert address == "10.13.0.200", reply

phase, slot = sys.argv[1:]
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.bind(("10.14.0.100", 24000 + ("control", "primary", "backup", "restored").index(phase)))
udp.settimeout(2)
udp.connect((address, 9000))
udp.send(phase.encode())
try:
    reply = udp.recv(512)
except TimeoutError:
    assert phase == "control"
    print("NO_NAT_TIMEOUT")
    sys.exit(0)
assert phase != "control"
echo, ingress, peer, translated = reply.decode().split()
assert (echo, ingress, peer) == (phase, slot, f"192.0.{2+int(slot)}.2"), reply
import ctypes as ct
import struct
from socket import inet_aton

import tcx
maps = {}
for mid in tcx.map_ids():
    fd = tcx.map_fd(mid)
    info = tcx.map_info(fd)
    name = info.raw[24:40].rstrip(b"\0")
    if name in (b"forward", b"reverse"):
        assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
        maps[name] = fd

# ownct tuple stores addresses and ports in network order and protocol as u32.

host, local = udp.getsockname()
assert host == "10.14.0.100"
key = inet_aton(host) + inet_aton(address) + struct.pack("!HH", local, 9000) + struct.pack("=I", 17)
inside = ct.create_string_buffer(key)
port = ct.create_string_buffer(2)
assert tcx.lookup(maps[b"forward"], inside, port) == 0
wire = inet_aton(peer) + key[4:8] + port.raw + key[10:]
binding = ct.create_string_buffer(24)
assert tcx.lookup(maps[b"reverse"], wire, binding) == 0
assert binding.raw[:16] == key


assert port.raw == struct.pack("!H", int(translated))
print("ROUNDTRIP", phase, peer, translated, "ownct matched")
"""

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    parser.add_argument("--external-baseline", action="store_true",
                        help="select via the wan_lab example and restart serve for each phase")
    args = parser.parse_args()
    if args.external_baseline:
        lab = Path(os.environ.get("LOIMI_WAN_LAB", args.binary.parent / "examples/wan_lab"))
        if not lab.is_file() or not os.access(lab, os.X_OK):
            parser.error(f"external baseline requires {lab} (cargo build --release --example wan_lab)")
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        work = Path(tmp)
        empty = work / "empty"
        empty.mkdir()
        image = work / "wan.img"
        subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(empty),
                        "--output", str(work / "base.img"), "--keep-rootfs",
                        "--init-c", str(HARNESS / "poweroff.c")], check=True, timeout=90)
        root = work / "rootfs"
        shutil.copy2(args.binary, work / "loimi")
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount")]
        if args.external_baseline:
            extras.append(Path(shutil.copy2(lab, work / "wan_lab")))
        copy_extras(root, [*extras, work / "loimi"], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py", "http_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        (root / "peer.py").write_text(PEER)

        (root / "await_route.py").write_text(AWAIT_ROUTE)
        backup = CONFIG.replace("wan0", "wan1").replace("192.0.2.", "192.0.3.")
        if args.external_baseline:
            (root / "policy.py").write_text(POLICY)
            (root / "wan1.kdl").write_text(backup)
        else:
            prefix, rest = CONFIG.split("wan {")
            _, lan = rest.split("lan {")
            links = []
            for index, config in enumerate((CONFIG, backup)):
                wan = config.split("wan {")[1].split("lan {")[0]
                links.append(f'uplink "link{index}" {{\npriority {10 + index}\nwan {{{wan}}}\n')
            lan = lan.replace('wan-interface "wan0"', 'wan-interface "wan0"\nwan-interface "wan1"')
            (root / "multi.kdl").write_text(prefix + "".join(links) + "lan {" + lan)
        init = INIT.replace("@EXTERNAL@", "yes" if args.external_baseline else "no")
        control = CONFIG.split("wan-interface ")[0] + "masquerade #false\n}\n"
        (root / "control.kdl").write_text(control)
        for name, content in (("init.sh", init), ("wan0.kdl", CONFIG), ("probe.py", PROBE)):
            (root / name).write_text(content)
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=60, check=True, text=True)
        lines = result.stdout.splitlines()

        for line in lines:
            if line.startswith(("VERIFIED ", "POLICY ", "ROUNDTRIP ", "PEER ", "NO_NAT_", "CLEAN_MULTI")):
                print(line)
        if not args.external_baseline:
            phases = [line.split()[1:] for line in lines if line.startswith("VERIFIED ")][1:]
            if [row[0] for row in phases] != ["primary", "backup", "restored"] or len({row[1] for row in phases}) != 1:
                raise SystemExit("\n".join(lines[-35:]))
        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_MULTI", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
