#!/usr/bin/env python3
"""KVM preferred-client failover and unlisted-client ECMP with real NAT round trips."""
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
from active_wan import INIT as ACTIVE_INIT, PROBE as ACTIVE_PROBE
from weighted_health import SERVICE, STATUS

INIT = ACTIVE_INIT.split("for phase in control active; do")[0] + """
start_services() {
    ip netns exec router0 python3 /service.py 0 "$1" &
    first=$!
    ip netns exec router1 python3 /service.py 1 "$1" &
    second=$!
}
stop_service() {
    kill "$1"
    wait "$1" || test "$?" = 143
}
rules=$(ip -4 rule show)
initial_routes=$(ip -4 route show table all)
start_services healthy
for phase in control active; do
    loimi serve --config "/$phase.toml" --start-lan &
    pid=$!
    ip -n client -4 addr flush dev eth1 scope global
    ip -n client -4 route flush dev eth1
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    if test "$phase" = control; then
        ip netns exec client python3 /control.py control
    else
        ip -n client addr add 10.14.0.101/24 dev eth1
        for stage in healthy degraded restored; do
            case "$stage" in
                degraded) stop_service "$first" ;;
                restored) ip netns exec router0 python3 /service.py 0 restored & first=$! ;;
            esac
            python3 /status.py "$stage"
            if test "$stage" = healthy; then
                ip -4 rule del priority 21000 from 10.14.0.100 iif lan0 lookup 41000
                python3 -c 'import subprocess, time
for _ in range(60):
    if "21000:" in subprocess.check_output(["ip", "-4", "rule"], text=True): break
    time.sleep(0.1)
else: raise AssertionError("client preference not repaired")'
            fi
            for dev in wan0 wan1; do
                read -r carrier < /sys/class/net/$dev/carrier
                test "$carrier" = 1
            done
            ip netns exec client python3 /probe.py "$stage" 10.14.0.100
            ip netns exec client python3 /probe.py "$stage" 10.14.0.101
            kill -0 "$pid"
            echo VERIFIED "$stage" "$pid"
        done
    fi
    kill "$pid"
    wait "$pid"
    check_clean
    test "$(ip -4 rule show)" = "$rules"
    test "$(ip -4 route show table all)" = "$initial_routes"
done
stop_service "$first"
stop_service "$second"
check_conflict() {
    before_rules=$(ip -4 rule show)
    before_routes=$(ip -4 route show table all)
    if loimi serve --config /active.toml --start-lan 2>/conflict; then exit 1; fi
    python3 -c 'assert "WAN preference conflict" in open("/conflict").read()'
    test "$before_rules" = "$(ip -4 rule show)"
    test "$before_routes" = "$(ip -4 route show table all)"
    check_clean
}
ip rule add priority 21000 from 198.51.100.11 lookup main
check_conflict
ip rule del priority 21000 from 198.51.100.11 lookup main
ip route add blackhole 203.0.113.0/24 table 41000
check_conflict
ip route del blackhole 203.0.113.0/24 table 41000
echo CLEAN_ACTIVE
"""

PROBE = r"""
import socket, sys, time
stage, client = sys.argv[1:]
address = "10.13.0.200"
base = {"healthy": 25000, "degraded": 26000, "restored": 27000}[stage]
flows = []
for port in range(base, base + 64):
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind((client, port))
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
    if stage == "degraded":
        assert counts == [0, 64], counts
    elif client == "10.14.0.100":
        assert counts == [64, 0], counts
    else:
        assert all(counts), counts
    print("ROUNDTRIP", stage, client, epoch, "wan0", counts[0], "wan1", counts[1], flush=True)
    time.sleep(0.5)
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
        (root / "status.py").write_text(STATUS.replace("@TOKEN@", TOKEN).replace('in "01"', 'in ("0" if stage == "restored" else "01")'))

        prefix, rest = CONFIG.split("[wan]")
        wan, lan = rest.split("[lan]")
        links = []
        for index, weight in enumerate((1, 2)):
            link = wan.replace("wan0", f"wan{index}").replace("192.0.2.", f"192.0.{2+index}.")
            preference = 'prefer_clients = ["10.14.0.100"]\n' if index == 0 else ""
            links.append(f'[[uplinks]]\nid = "link{index}"\npriority = {10 + index}\nweight = {weight}\nprobe = {{ tcp = "192.0.{2+index}.1:8080", failures = 2 }}\n{preference}[uplinks.wan]{link}')
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "active.toml").write_text(prefix + "".join(links) + "[lan]" + lan)
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("control.py", ACTIVE_PROBE), ("service.py", SERVICE), ("init.sh", INIT), ("probe.py", PROBE)):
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
            if line.startswith(("STATUS ", "ECMP ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
