#!/usr/bin/env python3
"""Offline KVM dual DHCP multi-WAN weighted active uplink test with no upstream LAN route and no pre-installed NAT."""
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


from active_wan import INIT, STATUS, PROBE
from mixed_wan import DHCP

SETUP = """    ip netns exec "$ns" python3 /dhcp$i.py &
    ip -n "$ns" addr add 192.0.$((2+i)).53/32 dev lo
    ip netns exec "$ns" python3 -c 'import dns_server as d, sys; d.LISTEN=sys.argv[1]; d.main()' 192.0.$((2+i)).53 &
"""

LEASES = """        for i in 0 1; do
            addr=$(ip -4 -o addr show dev wan$i)
            echo LEASE "$addr"
            case "$addr" in *"192.0.$((2+i)).2/24 "*) ;; *) exit 1 ;; esac
        done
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
            (root / f"dhcp{i}.py").write_text(DHCP.replace("192.0.3.", f"192.0.{2+i}."))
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
        init = INIT.replace(peer, SETUP + peer).replace(policy, LEASES + policy)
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

        acks = {f"DHCP_ACK 192.0.{n}.2 DNS 192.0.{n}.53" for n in (2, 3)}
        if not acks.union({"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}).issubset(lines):
            # A carrier transition can close management before the test fails.
            # Keep the earlier service and link events, not just shutdown output.
            raise SystemExit(result.stdout)


if __name__ == "__main__":
    main()
