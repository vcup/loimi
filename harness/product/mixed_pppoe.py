#!/usr/bin/env python3
"""Offline KVM static → managed PPPoE → static with PAP and ownct round trips."""
import argparse
import inspect
import re
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack


from wan_smoke import CONFIG, check_guest_runtime
from multi_wan import INIT, PEER, AWAIT_ROUTE, PROBE

import pppoe_smoke as ac
from pppoe_smoke import ACCOUNT, PASSWORD


def prepare_ppp(root):
    (root / "etc/ppp/peers").mkdir(parents=True)
    peer = root / "etc/ppp/peers/loimi-wan"
    peer.write_text(f"plugin pppoe.so\nnic-wan1\nifname ppp0\nuser {ACCOUNT}\nnoauth\nnoipdefault\ndefaultroute\nmtu 1492\nmru 1492\n")
    peer.chmod(0o600)
    secrets = root / "etc/ppp/pap-secrets"
    secrets.write_text(f"{ACCOUNT} * {PASSWORD}\n")
    secrets.chmod(0o600)
    (root / "run").mkdir(exist_ok=True)
    (root / "var").mkdir(exist_ok=True)
    (root / "var/run").symlink_to("../run")

    plugin, = Path("/usr/lib/pppd").glob("*/pppoe.so")
    for source in ("/usr/bin/pppd", "/usr/lib/ossl-modules/legacy.so", str(plugin)):
        libs = subprocess.check_output(["ldd", source], text=True)
        for path in [source, *re.findall(r"(/[^ ]+) [(]", libs)]:
            dest = root / path[1:].replace("usr/lib64/", "usr/lib/")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(path, dest)



    # Run the existing access concentrator on the isolated router1 veth.
    program = f"""import socket, struct
ACCOUNT = {ACCOUNT!r}
PASSWORD = {PASSWORD!r}
REJECT_SID = {ac.REJECT_SID}
"""
    program += inspect.getsource(ac.checksum) + inspect.getsource(ac.reply)
    program += r"""
def udp_reply(ip, sid, observed):
    if ip[12:15] == bytes([10, 14, 0]):
        raise ValueError(f"LAN source leaked on PPP session {sid}: {socket.inet_ntoa(ip[12:16])}")
    if len(ip) < 28 or ip[9] != 17 or ip[16:20] != socket.inet_aton("10.13.0.200"):
        return None
    src, dst = ip[12:16], ip[16:20]
    port, service, length, check = struct.unpack_from("!HHHH", ip, 20)
    payload = ip[28:]
    print(f"PPP_UDP sid={sid} source={socket.inet_ntoa(src)}:{port} payload={payload!r}")
    if src != socket.inet_aton(f"192.0.2.{sid + 1}") or service != 9000 or payload != b"backup":
        raise ValueError("unexpected PPPoE UDP source or probe")
    pseudo = src + dst + struct.pack("!HH", 17, length)
    if checksum(ip[:20]) or length != len(ip) - 20 or (check and checksum(pseudo + ip[20:])):
        raise ValueError("invalid outbound UDP or IPv4 checksum/length")
    observed.add(sid)
    data = payload + f" 1 {socket.inet_ntoa(src)} {port}".encode()
    udp = struct.pack("!HHHH", service, port, len(data) + 8, 0) + data
    check = checksum(dst + src + struct.pack("!HH", 17, len(udp)) + udp) or 0xffff
    udp = udp[:6] + struct.pack("!H", check) + data
    header = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(udp), sid, 0, 64, 17, 0) + dst + src
    return header[:10] + struct.pack("!H", checksum(header)) + header[12:] + udp



sock = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
sock.bind(("edge", 0))
while True:
    frame, addr = sock.recvfrom(2048)
    if addr[2] != socket.PACKET_OUTGOING:
        for response in reply(frame, 1, set(), ipv6=False, observed_ipv6=set()):
            sock.send(response)
"""
    (root / "ac.py").write_text(program)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    parser.add_argument("--baseline-ppp-rpf", action="store_true",
                        help="Expect effective ppp0 rp_filter=0 on the ef41002 baseline")
    parser.add_argument("--auto-ingress", action="store_true", help="Derive active WAN ingress from the selected uplink")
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
        for name in ("dhcp_client.py", "dns_server.py", "http_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        prepare_ppp(root)
        (root / "peer.py").write_text(PEER)
        route = AWAIT_ROUTE.replace('f"via 192.0.{2+slot}.1 dev wan{slot} "',
                                    '("dev ppp0 " if slot else "via 192.0.3.1 dev wan0 ")')
        (root / "await_route.py").write_text(route)
        prefix, rest = CONFIG.replace("192.0.2.", "192.0.3.").split("[wan]")
        wan, lan = rest.split("[lan]")
        if args.auto_ingress:
            lan = lan.replace('wan_interface = ["wan0"]', '')
            assert "wan_interface" not in lan
        lan = lan.replace('dns_upstreams = ["10.13.0.200:53"]', "")

        (root / "multi.toml").write_text(f"""{prefix}[[uplinks]]
id = "primary"
priority = 10
dns_upstreams = ["10.13.0.200:53"]
[uplinks.wan]{wan}[[uplinks]]
id = "backup"
priority = 11
[uplinks.wan]
mode = "pppoe"
interface = "ppp0"
peer = "loimi-wan"
[lan]{lan}""")
        init = INIT.replace("@EXTERNAL@", "no").replace("ip route add 255.255.255.255/32 dev lan0", "")
        init = init.replace('    ip -n "$ns" addr add 192.0.$((2+i)).1/24 dev edge', '''    if test "$i" = 1; then
        ip -n router1 link set edge address 02:00:00:00:00:01 up
        ip netns exec router1 python3 -u /ac.py &
        continue
    fi
    ip -n router0 addr add 192.0.3.1/24 dev edge''')
        init = init.replace('    kill -0 "$pid"', '''    if test "$phase" != control; then
        dev=wan0
        if test "$phase" = backup; then dev=ppp0; fi
        read -r value < /proc/sys/net/ipv4/conf/$dev/rp_filter
        read -r global < /proc/sys/net/ipv4/conf/all/rp_filter
        echo RPF "$dev" "$value" "$global"
    fi
    kill -0 "$pid"''')
        # Use the same destination on both paths, independent of DNS.
        probe = PROBE[:PROBE.index("with socket")] + 'address = "10.13.0.200"\n' + PROBE[PROBE.index("phase, slot ="):]
        probe = probe.replace("2+int(slot)", "3-int(slot)")
        control = CONFIG.replace("192.0.2.", "192.0.3.").split("wan_interface =")[0] + "masquerade = false\n"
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
            if line.startswith(("VERIFIED ", "RPF ", "PPP_", "ROUNDTRIP ", "PEER ", "NO_NAT_", "CLEAN_MULTI")):
                print(line)
        phases = [line.split()[1:] for line in lines if line.startswith("VERIFIED ")][1:]
        if [row[0] for row in phases] != ["primary", "backup", "restored"] or len({row[1] for row in phases}) != 1:
            raise SystemExit("\n".join(lines[-35:]))
        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_MULTI", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


        filters = [line.split()[1:] for line in lines if line.startswith("RPF ")]
        expected = [("wan0", 1), ("ppp0", 0 if args.baseline_ppp_rpf else 1), ("wan0", 1)]
        effective = [(dev, max(int(local), int(all_value))) for dev, local, all_value in filters]
        if effective != expected:
            raise SystemExit(f"expected effective rp_filter {expected}, got {effective}")


if __name__ == "__main__":
    main()