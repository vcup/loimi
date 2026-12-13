#!/usr/bin/env python3
"""KVM: two DHCP uplinks renew via the same gateway on separate links."""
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


from same_subnet import INIT, PROBE, STATUS, substitute
from dual_dhcp import SETUP, LEASES
from mixed_wan import DHCP

SETUP = SETUP.replace("192.0.$((2+i)).53", "192.0.2.53")
LEASES = substitute(LEASES, "192.0.$((2+i)).2", "192.0.2.$((2+i))")

# Inspect the destination as well as ciaddr to exclude broadcast rebinds.
RECEIVE = """sock.setsockopt(socket.IPPROTO_IP, 8, 1)  # Linux IP_PKTINFO
    data, ancillary, _, source = sock.recvmsg(2048, 128)
    destination = ancillary[0][2][8:12]"""
RENEW = """if request == 3 and data[12:16] != bytes(4):
        print("DHCP_REQUEST", source, socket.inet_ntoa(destination), flush=True)
        assert destination == server and source == ("@LOCAL@", 68)
        assert data[12:16] == ip("@LOCAL@")
        open("/renew-@LOCAL@", "w").close()
        print("DHCP_T1", source[0], flush=True)
    print("DHCP_OFFER"""

DHCP = DHCP.replace("192.0.3.2", "@LOCAL@").replace("192.0.3.", "192.0.2.")
DHCP = substitute(DHCP, "data, _ = sock.recvfrom(2048)", RECEIVE)
DHCP = substitute(DHCP, "1, 44, 255", "0, 120 if data[12:16] != bytes(4) else 40, 58, 4, 0, 0, 0, 5, 255")
DHCP = substitute(DHCP, '("255.255.255.255", 68)',
                  'source if data[12:16] != bytes(4) else ("255.255.255.255", 68)')
DHCP = substitute(DHCP, 'print("DHCP_OFFER', RENEW)

WAIT = """        python3 -c 'import os, time
for _ in range(120):
    if all(os.path.exists(f"/renew-192.0.2.{i}") for i in (2, 3)):
        break
    time.sleep(0.1)
else:
    raise SystemExit("missing unicast T1 renewal")
import json, subprocess
for dev in ("wan0", "wan1"):
    for _ in range(50):
        link, = json.loads(subprocess.check_output(["ip", "-j", "-4", "addr", "show", "dev", dev]))
        addr, = link["addr_info"]
        if 100 <= addr["valid_life_time"] <= 120:
            break
        time.sleep(0.1)
    else:
        raise AssertionError((dev, addr))'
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
        (root / "status.py").write_text(STATUS.replace("@TOKEN@", TOKEN))

        prefix, rest = CONFIG.split("[wan]")

        _, lan = rest.split("[lan]")
        links = []
        for i in range(2):
            (root / f"dhcp{i}.py").write_text(DHCP.replace("@LOCAL@", f"192.0.2.{2+i}"))
            links.append(f'''[[uplinks]]
id = "link{i}"
priority = {10+i}
weight = {1+i}
[uplinks.wan]
mode = "dhcp"
interface = "wan{i}"
''')
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "active.toml").write_text(prefix + "".join(links) + "[lan]" + lan)
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        peer = '    ip netns exec "$ns" python3 /peer.py'
        policy = '        read -r current < "$policy"'
        assert INIT.count(peer) == INIT.count(policy) == 1
        init = INIT.replace(peer, SETUP + peer).replace(policy, WAIT + LEASES + policy)
        for name, content in (("init.sh", init), ("probe.py", PROBE)):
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
            if line.startswith(("LEASE ", "DHCP_", "RP_FILTER ", "ONLINE ", "ECMP ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        acks = {f"DHCP_ACK 192.0.2.{n} DNS 192.0.2.53" for n in (2, 3)}
        acks.update(f"DHCP_T1 192.0.2.{n}" for n in (2, 3))
        if not acks.union({"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}).issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()
