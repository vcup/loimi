#!/usr/bin/env python3
"""KVM: weighted WANs on separate links sharing a subnet and gateway."""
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


from active_wan import INIT, PROBE, STATUS


def substitute(template, old, new):
    if template.count(old) != 1:
        raise ValueError(f"Expected one active WAN fixture fragment: {old}")
    return template.replace(old, new)


INIT = substitute(INIT, "192.0.$((2+i)).1/24", "192.0.2.1/24")
PROBE = substitute(PROBE, "192.0.{2+int(slot)}.2", "192.0.2.{2+int(slot)}")
STATUS += 'assert all(hop["gateway"] == "192.0.2.1" for hop in routes[0]["nexthops"])\n'

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))

    parser.add_argument("--auto-ingress", action="store_true",
                        help="omit lan.wan_interface and verify strict validation on both weighted WANs")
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
        wan, lan = rest.split("[lan]")
        links = []
        for index, weight in enumerate((1, 2)):
            link = wan.replace("wan0", f"wan{index}").replace("192.0.2.2/24", f"192.0.2.{2+index}/24")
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
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=60, check=True, text=True)
        lines = result.stdout.splitlines()

        for line in lines:
            if line.startswith(("RP_FILTER ", "ONLINE ", "ECMP ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "CLEAN_ACTIVE")):
                print(line)

        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_ACTIVE", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()