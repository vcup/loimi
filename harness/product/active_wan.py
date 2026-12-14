#!/usr/bin/env python3
"""Offline KVM single-process multi-WAN weighted active uplink test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from wan_smoke import CONFIG, check_guest_runtime
from multi_wan import PEER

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
policy=/proc/sys/net/ipv4/fib_multipath_hash_policy
read -r original < "$policy"
check_clean() {
    read -r current < "$policy"
    test "$current" = "$original"
    for dev in wan0 wan1; do
        routes=$(ip -4 route show table all dev "$dev")
        test -z "$routes"
    done
    test -z "$(ip route show default)"
    for dev in lan0 wan0 wan1; do
        for direction in ingress egress; do
            filters=$(tc filter show dev "$dev" "$direction")
            test -z "$filters"
        done
    done
}
check_clean

check_ingress() {
    read -r global < /proc/sys/net/ipv4/conf/all/rp_filter
    read -r first < /proc/sys/net/ipv4/conf/wan0/rp_filter
    read -r second < /proc/sys/net/ipv4/conf/wan1/rp_filter
    echo RP_FILTER "$1" all "$global" wan0 "$first" wan1 "$second"
    # Linux uses max(all, interface). Keep all zero to isolate each WAN.
    test "$global:$first:$second" = "0:$2:$3"
}

for phase in control active; do
    if test "$phase" = active && test -f /auto-ingress; then
        echo 0 > /proc/sys/net/ipv4/conf/all/rp_filter
        echo 0 > /proc/sys/net/ipv4/conf/wan0/rp_filter
        echo 2 > /proc/sys/net/ipv4/conf/wan1/rp_filter
        check_ingress baseline 0 2
    fi
    loimi serve --config "/$phase.toml" --start-lan &
    pid=$!
    ip -n client -4 addr flush dev eth1 scope global
    ip -n client -4 route flush dev eth1
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    kill -0 "$pid"
    if test "$phase" = active; then
        read -r current < "$policy"
        test "$current" = 1
        ip -j route show default | python3 /status.py
        if test -f /auto-ingress; then check_ingress active 1 1; fi
    fi
    ip netns exec client python3 /probe.py "$phase"
    if test "$phase" = active && test -f /online_apply.py; then
        python3 /online_apply.py
        ip netns exec client python3 /probe.py "$phase"
    fi
    kill -0 "$pid"
    echo VERIFIED "$phase" "$pid"
    kill "$pid"
    wait "$pid"
    check_clean
    if test "$phase" = active && test -f /auto-ingress; then
        check_ingress restored 0 2
    fi
done
echo CLEAN_ACTIVE
"""

STATUS = r"""
import http.client
import json
import sys

routes = json.load(sys.stdin)
print("ECMP", routes)
assert {hop["dev"]: hop["weight"] for hop in routes[0]["nexthops"]} == {"wan0": 1, "wan1": 2}
conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
response = conn.getresponse()
assert response.status == 200, response.status
state = json.load(response)
assert sorted(state["active_uplink_ids"]) == ["link0", "link1"]
assert state["offline"] is False
print("ONLINE", *state["active_uplink_ids"])
"""

ONLINE_APPLY = r"""
import copy
import http.client
import json
import time
from pathlib import Path


def request(path, method="GET", body=None, status=200):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    try:
        conn.request(method, "/api/v1/wan/" + path, body, {
            "Authorization": "Bearer @TOKEN@",
            "Content-Type": "application/json",
        })
        reply = conn.getresponse()
        data = json.load(reply)
        assert reply.status == status, (reply.status, data)
        return data
    finally:
        conn.close()


def apply(previous, candidate, expected_status):
    operation = request("apply", "POST", json.dumps({
        "expected_uplinks": previous, "uplinks": candidate,
    }), status=202)
    assert operation["status"] == "applying", operation
    deadline = time.monotonic() + 55
    while time.monotonic() < deadline:
        try:
            state = request("apply")
        except (OSError, http.client.HTTPException):
            time.sleep(0.1)
            continue
        assert operation["operation_id"] == state["operation_id"], state
        if state["status"] != "applying":
            assert state["status"] == expected_status, state
            return
        time.sleep(0.1)
    raise AssertionError((operation, "WAN apply did not finish"))


original = request("config")["uplinks"]
good = copy.deepcopy(original)
good[1]["weight"] = 3
apply(original, good, "applied")
saved = Path("/tmp/network.toml.wan-settings.json")
before = saved.read_bytes()
assert json.loads(before)["uplinks"] == good
assert sorted(request("status")["active_uplink_ids"]) == ["link0", "link1"]
print("ONLINE_APPLY_DUAL_READY", flush=True)

bad = copy.deepcopy(good)
# The router has live carrier and a responsive gateway, but no server on this TCP port.
bad[1]["probe"] = {"tcp": "192.0.3.1:19001", "failures": 10}
apply(good, bad, "rolled_back")
assert saved.read_bytes() == before
assert request("config")["uplinks"] == good
assert sorted(request("status")["active_uplink_ids"]) == ["link0", "link1"]
print("ONLINE_APPLY_BAD_PROBE_ROLLED_BACK", flush=True)
"""

PROBE = r"""
import time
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


if sys.argv[1] == "control":
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(2)
        udp.sendto(b"control", (address, 9000))
        try:
            raise AssertionError(udp.recv(512))
        except TimeoutError:
            print("NO_NAT_TIMEOUT")
            sys.exit(0)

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
    counts = [0, 0]
    for index, udp in enumerate(flows):
        reply = udp.recv(512).decode()
        token, slot, host, port = reply.split()
        assert token == f"{epoch}-{index}", reply
        assert slot in ("0", "1") and host == f"192.0.{2+int(slot)}.2", reply
        assert 0 < int(port) <= 65535, reply
        wire = (slot, host, port)
        assert bindings.setdefault(index, wire) == wire, (index, bindings[index], wire)
        counts[int(slot)] += 1
    assert len(set(bindings.values())) == len(flows)
    assert all(counts), counts
    print("ROUNDTRIP", epoch, "wan0", counts[0], "wan1", counts[1], flush=True)
    time.sleep(0.5)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))

    parser.add_argument("--auto-ingress", action="store_true",
                        help="omit lan.wan_interface and verify strict validation on both weighted WANs")
    parser.add_argument("--online-apply", action="store_true",
                        help="also require all weighted links ready before saving online settings")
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
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        (root / "peer.py").write_text(PEER)
        (root / "status.py").write_text(STATUS.replace("@TOKEN@", TOKEN))
        if args.online_apply:
            (root / "online_apply.py").write_text(ONLINE_APPLY.replace("@TOKEN@", TOKEN))

        prefix, rest = CONFIG.split("[wan]")
        wan, lan = rest.split("[lan]")
        links = []
        for index, weight in enumerate((1, 2)):
            link = wan.replace("wan0", f"wan{index}").replace("192.0.2.", f"192.0.{2+index}.")
            links.append(f'[[uplinks]]\nid = "link{index}"\npriority = {10 + index}\nweight = {weight}\n[uplinks.wan]{link}')
        if args.auto_ingress:
            (root / "auto-ingress").touch()
            lan = lan.replace('wan_interface = ["wan0"]\n', "")
            assert "wan_interface" not in lan
        else:
            lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "active.toml").write_text(prefix + "".join(links) + "[lan]" + lan)
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("init.sh", INIT), ("probe.py", PROBE)):
            (root / name).write_text(content)
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            timeout=120 if args.online_apply else 60, check=True, text=True)
        lines = result.stdout.splitlines()

        for line in lines:
            if line.startswith(("RP_FILTER ", "ONLINE ", "ONLINE_APPLY_", "ECMP ", "VERIFIED ",
                                "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        expected = {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}
        if args.online_apply:
            expected.update(("ONLINE_APPLY_DUAL_READY", "ONLINE_APPLY_BAD_PROBE_ROLLED_BACK"))
        if not expected.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
