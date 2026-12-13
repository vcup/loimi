#!/usr/bin/env python3
"""Offline KVM static → native DHCP → static with DNS and ownct round trips."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack


from wan_smoke import CONFIG, check_guest_runtime
from multi_wan import INIT, PEER, AWAIT_ROUTE, PROBE

# One client, one lease. The resolver differs from both router and static DNS.
DHCP = r"""
import socket
from socket import inet_aton as ip
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, b"edge")
sock.bind(("", 67))
server = ip("192.0.3.1")
while True:
    data, _ = sock.recvfrom(2048)
    offset = 240
    while offset < len(data) and data[offset] != 255:
        kind = data[offset]
        if kind == 53:
            request = data[offset + 2]
            break
        offset += 1 if not kind else 2 + data[offset + 1]
    else:
        continue
    if request not in (1, 3):
        continue
    header = bytes([2]) + data[1:16] + ip("192.0.3.2") + server + data[24:240]
    options = (bytes([53, 1, 2 if request == 1 else 5, 54, 4]) + server
               + bytes([1, 4, 255, 255, 255, 0, 3, 4]) + server
               + bytes([6, 4]) + ip("192.0.3.53")
               + bytes([51, 4, 0, 0, 1, 44, 255]))
    sock.sendto((header + options).ljust(300, b"\0"), ("255.255.255.255", 68))
    print("DHCP_OFFER" if request == 1 else "DHCP_ACK", "192.0.3.2 DNS 192.0.3.53", flush=True)
"""

SETUP = """    if test "$i" = 1; then
        ip -n router1 addr add 192.0.3.53/32 dev lo
        ip netns exec router1 python3 /dhcp.py &
        ip netns exec router1 python3 -c 'import dns_server as d; d.LISTEN="192.0.3.53"; d.ANSWER_A="10.13.0.201"; d.main()' &
    else
        ip netns exec router0 python3 -c 'import dns_server as d; d.LISTEN="10.13.0.200"; d.main()' &
    fi"""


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
        for name in ("dhcp_client.py", "dns_server.py", "http_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        (root / "peer.py").write_text(PEER.replace('"10.13.0.200"', '("10.13.0.201" if sys.argv[1] == "1" else "10.13.0.200")'))

        (root / "await_route.py").write_text(AWAIT_ROUTE)
        (root / "dhcp.py").write_text(DHCP)
        prefix, rest = CONFIG.split("[wan]")
        wan, lan = rest.split("[lan]")
        lan = lan.replace('dns_upstreams = ["10.13.0.200:53"]', "")
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "multi.toml").write_text(f"""{prefix}[[uplinks]]
id = "primary"
priority = 10
dns_upstreams = ["10.13.0.200:53"]
[uplinks.wan]{wan}[[uplinks]]
id = "backup"
priority = 11
[uplinks.wan]
mode = "dhcp"
interface = "wan1"
[lan]{lan}""")
        start = INIT.index('    ip netns exec "$ns" python3 -c')
        end = INIT.index("\n", start)
        init = (INIT[:start] + SETUP + INIT[end:]).replace("@EXTERNAL@", "no")
        init = init.replace("10.13.0.200/32", "10.13.0.$((200+i))/32")
        init = init.replace("ip route add 255.255.255.255/32 dev lan0", "")
        # Requery the same name across switches to catch stale answers.
        probe = PROBE.replace('    assert address == "10.13.0.200", reply', '''
    print("DNS", sys.argv[1], address)
    assert address == ("10.13.0.201" if sys.argv[1] == "backup" else "10.13.0.200"), reply
''')
        assert "ip route add" not in init and "DNS" in probe
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("init.sh", init), ("probe.py", probe)):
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
            if line.startswith(("VERIFIED ", "DHCP_", "DNS ", "ROUNDTRIP ", "PEER ", "NO_NAT_", "CLEAN_MULTI")):
                print(line)
        phases = [line.split()[1:] for line in lines if line.startswith("VERIFIED ")][1:]
        if [row[0] for row in phases] != ["primary", "backup", "restored"] or len({row[1] for row in phases}) != 1:
            raise SystemExit("\n".join(lines[-35:]))
        if not {"DNS primary 10.13.0.200", "DNS backup 10.13.0.201", "DNS restored 10.13.0.200",
                "DHCP_ACK 192.0.3.2 DNS 192.0.3.53", "NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_MULTI", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()