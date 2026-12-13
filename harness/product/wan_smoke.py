#!/usr/bin/env python3
"""Offline KVM static WAN test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack

CONFIG = f"""version = 1
[management]
listen = "127.0.0.1:8443"
token = "{TOKEN}"
[dns]
upstreams = ["10.13.0.200:53"]
[network]
state_path = "/tmp/network.toml"
[wan]
interface = "wan0"
address = "192.0.2.2/24"
gateway = "192.0.2.1"
[lan]
enabled = true
interface = "lan0"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "/tmp/leases.toml"
forwarding_state_path = "/tmp/forwarding.toml"
dns_upstreams = ["10.13.0.200:53"]
wan_interface = ["wan0"]

source_validation = "rp_filter"
"""

INIT = """#!/bin/sh
set -eu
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
ip netns exec router python3 -c 'import dns_server; dns_server.LISTEN="10.13.0.200"; dns_server.main()' &
ip netns exec router python3 /http_server.py &
ip netns exec router python3 /peer.py &
observer=$!
check_clean() {
    routes=$(ip route show default)
    test -z "$routes"
    for dev in lan0 wan0; do
        for direction in ingress egress; do
            filters=$(tc filter show dev "$dev" "$direction")
            test -z "$filters"
        done
    done
}
check_clean
loimi serve --config /control.toml --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip -color=never route show default
ip -color=never route get 10.13.0.200
ip netns exec client python3 /probe.py control
kill "$pid"
wait "$pid"
check_clean
loimi serve --config /wan.toml --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for direction in ingress egress; do
    filters=$(tc filter show dev wan0 "$direction")
    case "$filters" in *bpf*) ;; *) exit 1 ;; esac
done
if ip -n router route get 10.14.0.100; then exit 1; fi
ip netns exec client python3 /probe.py
wait "$observer"
python3 /management.py
kill "$pid"
wait "$pid"
check_clean
echo CLEAN_WAN
"""

MANAGEMENT = f"TOKEN = {TOKEN!r}\n" + r"""
import http.client
import json
import re

def get(path, status, authenticated=False):
    headers = {"Authorization": "Bearer " + TOKEN} if authenticated else {}
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    try:
        conn.request("GET", path, headers=headers)
        response = conn.getresponse()
        assert response.status == status, (path, response.status)
        return response.headers.get_content_type(), response.read()
    finally:
        conn.close()

mime, html = get("/", 200)
assert mime == "text/html" and b"<html" in html.lower()
asset = re.search(rb"/[a-zA-Z0-9_-]+\.wasm", html)
assert asset, "missing wasm reference"
mime, wasm = get(asset.group().decode(), 200)
assert mime == "application/wasm" and wasm.startswith(b"\0asm\x01\0\0\0")
path = "/api/v1/wan/config"
get(path, 401)
mime, body = get(path, 200, authenticated=True)
assert mime == "application/json" and "wan0" in json.dumps(json.loads(body))
with open("/proc/modules") as loaded:
    modules = sorted(line.split()[0] for line in loaded)
print("MANAGEMENT_OK HTML wasm API 401/200 modules", *modules)
assert not any(name.startswith(("nf_", "nft_", "iptable", "xt_", "x_tables")) for name in modules)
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
if sys.argv[1:] == ["control"]:
    try:
        socket.create_connection((address, 8080), timeout=2)
    except TimeoutError:
        print("NO_NAT_TIMEOUT")
        sys.exit(0)
    raise AssertionError("unexpected connectivity without NAT")
http_conn = http.client.HTTPConnection(address, 8080, timeout=4)
http_conn.request("GET", "/peer")
response = http_conn.getresponse()
peer = json.load(response)["peer"]
assert response.status == 200 and peer == "192.0.2.2", peer

import ctypes as ct
import struct
from socket import inet_aton

bpf = ct.CDLL("libbpf.so.1")
maps = {}
mid = ct.c_uint()
while bpf.bpf_map_get_next_id(mid, ct.byref(mid)) == 0:
    fd = bpf.bpf_map_get_fd_by_id(mid)
    info = ct.create_string_buffer(256)
    size = ct.c_uint(len(info))
    assert bpf.bpf_obj_get_info_by_fd(fd, info, ct.byref(size)) == 0
    name = info.raw[24:40].rstrip(b"\0")
    if name in (b"forward", b"reverse"):
        assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
        maps[name] = fd

# ownct tuple stores addresses and ports in network order and protocol as u32.
inside = ct.create_string_buffer(16)
assert bpf.bpf_map_get_next_key(maps[b"forward"], None, inside) == 0
key = inside.raw
assert key[:8] == inet_aton("10.14.0.100") + inet_aton(address)
assert key[10:] == struct.pack("!H", 8080) + struct.pack("=I", 6)
port = ct.create_string_buffer(2)
assert bpf.bpf_map_lookup_elem(maps[b"forward"], inside, port) == 0
wire = inet_aton(peer) + key[4:8] + port.raw + key[10:]
binding = ct.create_string_buffer(24)
assert bpf.bpf_map_lookup_elem(maps[b"reverse"], wire, binding) == 0
assert binding.raw[:16] == key

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
    udp.settimeout(4)
    # The peer has no listener here. Its ICMP error must reach this socket.
    udp.connect((address, 9001))
    udp.send(b"probe")
    try:
        udp.recv(16)
    except ConnectionRefusedError:
        pass
    else:
        raise AssertionError("expected ICMP port unreachable")
    udp.connect((address, 9000))
    for payload in (b"udp-test", b"udp-test" * 512):
        udp.send(payload)
        assert udp.recv(8192) == payload

with socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP) as icmp:
    icmp.settimeout(4)
    request = struct.pack("!HHHH", 0x0800, 0, 123, 1) + b"echo"
    total = sum(struct.unpack("!6H", request))
    checksum = 65535 - ((total & 65535) + (total >> 16))
    icmp.sendto(request[:2] + struct.pack("!H", checksum) + request[4:], (address, 0))
    reply, src = icmp.recvfrom(128)
    assert src[0] == address and reply[20:22] == bytes(2) and reply[24:] == request[4:]
print("WAN_OK", address, peer)
"""

PEER = r"""
import socket
icmp = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.bind(("10.13.0.200", 9000))
udp.settimeout(20)
for expected in (b"udp-test", b"udp-test" * 512):
    data, src = udp.recvfrom(8192)
    assert src[0] == "192.0.2.2" and data == expected, src
    udp.sendto(data, src)
icmp.settimeout(5)
packet, src = icmp.recvfrom(128)
assert src[0] == "192.0.2.2" and packet[20] == 8 and packet.endswith(b"echo"), src
print("UDP_ICMP_PEER", src[0])
"""

def check_guest_runtime(root):
    # tc normally brings in libbpf via copy_extras; ownct loads it dynamically.
    if not (root / "usr/lib/libbpf.so.1").is_file():
        raise RuntimeError("guest requires libbpf.so.1 for ownct")
    for path in root.rglob("*"):
        if path.suffix == ".wasm" or path.name in {"ownct.bpf.o", "webui", "index.html"}:
            raise RuntimeError(f"unexpected external gateway asset: {path}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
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
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount", "tc")]
        copy_extras(root, [*extras, work / "loimi"], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth", "sch_ingress", "cls_bpf"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py", "http_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        (root / "peer.py").write_text(PEER)
        (root / "management.py").write_text(MANAGEMENT)
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("init.sh", INIT), ("wan.toml", CONFIG), ("probe.py", PROBE)):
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
        management = next((line for line in lines if line.startswith("MANAGEMENT_OK ")), None)
        if (not management or "WAN_OK 10.13.0.200 192.0.2.2" not in lines or "NO_NAT_TIMEOUT" not in lines
                or "CLEAN_WAN" not in lines or "LOIMI_VM_RESULT=0" not in lines
                or "UDP_ICMP_PEER 192.0.2.2" not in lines
                or not any(line.startswith("default via 192.0.2.1 dev wan0") for line in lines)
                or not any(line.startswith("10.13.0.200 via 192.0.2.1 dev wan0 src 192.0.2.2") for line in lines)):
            raise SystemExit("\n".join(lines[-35:]))
        print(management)
        print("Static WAN DHCP/DNS passed, no-NAT timeout, HTTP/UDP/ICMP peer 192.0.2.2, "
              "ICMP port unreachable, 4096-byte UDP echo, "
              "ownct TCP forward/reverse matched, WAN filters and default route removed")


if __name__ == "__main__":
    main()
