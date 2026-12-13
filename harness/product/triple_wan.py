#!/usr/bin/env python3
"""Offline KVM static, managed PPPoE and DHCP weighted active uplink test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from wan_smoke import CONFIG, check_guest_runtime

from dual_dhcp import DHCP, PEER
from mixed_pppoe import prepare_ppp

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

ip -n client link set eth1 address 02:00:00:00:14:64 up

for i in 0 1 2; do
    ns=router$i
    ip netns add "$ns"
    ip -n "$ns" link set lo up
    ip link add wan$i type veth peer name edge netns "$ns"
    ip link set wan$i up
    ip -n "$ns" link set edge address 02:00:00:00:00:01 up
    if test "$i" = 1; then
        ip netns exec "$ns" python3 -u /ac.py &
    else
        ip -n "$ns" addr add 192.0.$((2+i)).1/24 dev edge
        ip -n "$ns" addr add 10.13.0.200/32 dev lo
        ip netns exec "$ns" python3 /peer.py "$i" &
        if test "$i" = 2; then
            ip netns exec "$ns" python3 /dhcp.py &
        fi
    fi
    if ip -n "$ns" route get 10.14.0.100; then exit 1; fi
done
echo NO_RETURN_ROUTE
loimi serve --config /active.toml --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
kill -0 "$pid"
python3 -c 'import json,subprocess,time
deadline=time.monotonic()+25
while True:
    routes=json.loads(subprocess.check_output(["ip","-j","route","show","default"]))
    if len(routes)==1 and len(routes[0].get("nexthops",[]))==3: break
    assert time.monotonic()<deadline, routes
    time.sleep(0.2)'
test ! -e /etc/ppp/resolv.conf
ip -4 addr show
ip -j route show default | python3 /status.py
ip netns exec client python3 /probe.py active
kill -0 "$pid"
kill "$pid"
wait "$pid"
test -z "$(ip route show default)"
echo CLEAN_ACTIVE
"""


STATUS = r"""
import http.client
import json
import sys

routes = json.load(sys.stdin)
print("ECMP", routes)
assert {hop["dev"]: hop["weight"] for hop in routes[0]["nexthops"]} == {"wan0": 1, "ppp0": 2, "wan2": 3}
conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
response = conn.getresponse()
assert response.status == 200, response.status
state = json.load(response)
assert sorted(state["active_uplink_ids"]) == ["link0", "link1", "link2"]
assert state["offline"] is False
print("ONLINE", *state["active_uplink_ids"])
"""

PROBE = r"""
import time
import socket
import sys

address = "10.13.0.200"
flows = []
for port in range(25000, 25064):
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("10.14.0.100", port))
    udp.connect((address, 9000))
    udp.settimeout(3)
    flows.append(udp)

bindings = {}
for epoch in range(3):
    for index, udp in enumerate(flows):
        udp.send(f"{epoch}-{index}".encode())
    counts = [0, 0, 0]
    for index, udp in enumerate(flows):
        reply = udp.recv(512).decode()
        token, slot, host, port = reply.split()
        assert token == f"{epoch}-{index}", reply
        assert slot in ("0", "1", "2") and host == f"192.0.{2+int(slot)}.2", reply
        assert 0 < int(port) <= 65535, reply
        wire = (slot, host, port)
        assert bindings.setdefault(index, wire) == wire, (index, bindings[index], wire)
        counts[int(slot)] += 1
    assert len(set(bindings.values())) == len(flows)
    assert all(counts), counts
    print("ROUNDTRIP", epoch, "wan0", counts[0], "ppp0", counts[1], "wan2", counts[2], flush=True)
    time.sleep(0.5)
"""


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
                                           "veth", "sch_ingress", "cls_bpf", "pppoe"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)

        prepare_ppp(root)
        ac = root / "ac.py"
        program = ac.read_text().replace(' or payload != b"backup"', "")
        ac.write_text(program.replace("c00002", "c00003").replace("192.0.2.", "192.0.3."))
        (root / "dhcp.py").write_text(DHCP.replace("192.0.3.", "192.0.4."))
        (root / "peer.py").write_text(PEER)
        prefix, rest = CONFIG.split("[wan]")
        static, lan = rest.split("[lan]")
        lan = lan.replace('wan_interface = ["wan0"]', "")
        links = f'''[[uplinks]]
id = "link0"
priority = 10
weight = 1
[uplinks.wan]{static}
[[uplinks]]
id = "link1"
priority = 11
weight = 2
[uplinks.wan]
mode = "pppoe"
interface = "ppp0"
peer = "loimi-wan"

[[uplinks]]
id = "link2"
priority = 12
weight = 3
[uplinks.wan]
mode = "dhcp"
interface = "wan2"
'''
        (root / "active.toml").write_text(prefix + links + "[lan]" + lan)
        (root / "status.py").write_text(STATUS.replace("@TOKEN@", TOKEN))
        (root / "probe.py").write_text(PROBE)
        (root / "init.sh").write_text(INIT)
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
            if line.startswith(("DHCP_", "ONLINE ", "ECMP ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        if not {"DHCP_ACK 192.0.4.2 DNS 192.0.4.53", "NO_RETURN_ROUTE", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
