#!/usr/bin/env python3
"""Offline KVM dual PPPoE weighted active uplink test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from wan_smoke import CONFIG, check_guest_runtime

from active_wan import PROBE, STATUS
from mixed_pppoe import ACCOUNT, PASSWORD, prepare_ppp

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

for i in 0 1; do
    ns=router$i
    ip netns add "$ns"
    ip -n "$ns" link set lo up
    ip link add wan$i type veth peer name edge netns "$ns"
    ip link set wan$i up
    ip -n "$ns" link set edge address 02:00:00:00:00:01 up
    if ip -n "$ns" route get 10.14.0.100; then exit 1; fi
    ip netns exec "$ns" python3 -u /ac$i.py &
done
echo NO_RETURN_ROUTE
check_no_filters() {
    for dev in lan0 wan0 wan1; do
        for direction in ingress egress; do
            python3 /tcx.py "$dev" "$direction" 0
        done
    done
}
check_no_filters
test -z "$(ip -4 route show default)"
test ! -e /sys/class/net/ppp0
test ! -e /sys/class/net/ppp1
loimi serve --config /active.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
kill -0 "$pid"
python3 -c 'import json,subprocess,time
deadline=time.monotonic()+25
while True:
    routes=json.loads(subprocess.check_output(["ip","-j","route","show","default"]))
    if len(routes)==1 and len(routes[0].get("nexthops",[]))==2: break
    assert time.monotonic()<deadline, routes
    time.sleep(0.2)'
test ! -e /etc/ppp/resolv.conf
ip -4 addr show
ip -j route show default | python3 /status.py
ip netns exec client python3 /probe.py active
kill -0 "$pid"
kill "$pid"
wait "$pid"
test -z "$(ip -4 route show default)"
test ! -e /sys/class/net/ppp0
test ! -e /sys/class/net/ppp1
check_no_filters
python3 -c 'import glob; assert not glob.glob("/run/loimi-ppp-*")'
echo CLEAN_ACTIVE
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
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount")]
        copy_extras(root, [*extras, work / "loimi"], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth", "pppoe"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)

        prepare_ppp(root)
        ac = (root / "ac.py").read_text().replace(' or payload != b"backup"', "")
        prefix, rest = CONFIG.split("wan {")
        ac = ac.replace("if local not in options:",
                        'local += bytes.fromhex("8106c0000235")\n        if local not in options:')
        lan = rest.split("lan {")[1].replace('wan-interface "wan0"', "")
        links = []
        for i in range(2):
            # Each AC negotiates its own subnet and reports its slot on the wire.
            program = ac.replace("c00002", f"c0000{2+i}").replace("192.0.2.", f"192.0.{2+i}.")
            # Distinct per-line accounts prove each uplink uses its own credentials.
            username, password = f"dual-user-{i}", f"dual-secret-{i}"
            program = program.replace(f"ACCOUNT = {ACCOUNT!r}", f"ACCOUNT = {username!r}")
            program = program.replace(f"PASSWORD = {PASSWORD!r}", f"PASSWORD = {password!r}")
            assert f"ACCOUNT = {username!r}" in program and f"PASSWORD = {password!r}" in program
            (root / f"ac{i}.py").write_text(program.replace('f" 1 {socket', f'f" {i} {{socket'))
            links.append(f'''uplink "link{i}" {{
priority {10+i}
weight {i+1}
wan {{
mode "pppoe"
interface "ppp{i}"
device "wan{i}"
username "{username}"
password "{password}"
}}
}}
''')
        (root / "active.kdl").write_text(prefix + "".join(links) + "lan {" + lan)
        (root / "status.py").write_text(STATUS.replace("@TOKEN@", TOKEN).replace("wan0", "ppp0").replace("wan1", "ppp1"))
        probe = PROBE.split("with socket")[0] + 'address = "10.13.0.200"\n' + PROBE[PROBE.index("flows ="):]
        for name, content in (("init.sh", INIT), ("probe.py", probe.replace("wan0", "ppp0").replace("wan1", "ppp1"))):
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
            if line.startswith(("RP_FILTER ", "ONLINE ", "ECMP ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        if not {"NO_RETURN_ROUTE", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
