#!/usr/bin/env python3
"""Offline KVM single-process multi-WAN TCP health failover test with no upstream LAN route and no pre-installed NAT."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack
from wan_smoke import CONFIG, check_guest_runtime


from multi_wan import INIT, PEER, PROBE, AWAIT_ROUTE

SERVICE = r"""
import socket, sys
from pathlib import Path
phase = sys.argv[1]
with socket.create_server(("10.13.0.200", 8080)) as listener:
    while True:
        conn, (host, _) = listener.accept()
        conn.close()
        assert host == "192.0.2.2", host
        print("TCP_ACCEPT", phase, host, flush=True)
        Path("/" + phase).touch()
"""

PHASES = """
    case "$phase" in
        primary|restored)
            ip netns exec router0 python3 /service.py "$phase" &
            service=$! ;;
        backup)
            kill "$service"
            wait "$service" || test "$?" = 143 ;;
    esac
"""

CHECK = """
    read -r carrier < /sys/class/net/wan0/carrier
    test "$carrier" = 1
    echo CARRIER_UP "$phase"
    case "$phase" in
        primary|restored)
            python3 -c 'import pathlib, sys, time
for _ in range(100):
    if pathlib.Path("/" + sys.argv[1]).exists(): break
    time.sleep(0.1)
else: raise SystemExit("missing primary probe")' "$phase" ;;
    esac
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

        (root / "await_route.py").write_text(AWAIT_ROUTE.replace("+ 10", "+ (45 if slot == 0 else 15)"))
        backup = CONFIG.replace("wan0", "wan1").replace("192.0.2.", "192.0.3.")
        prefix, rest = CONFIG.split("[wan]")
        _, lan = rest.split("[lan]")
        links = []
        for index, config in enumerate((CONFIG, backup)):
            wan = config.split("[wan]")[1].split("[lan]")[0]
            probe = 'probe = { tcp = "10.13.0.200:8080", failures = 2 }\n' if index == 0 else ""
            links.append(f'[[uplinks]]\nid = "link{index}"\npriority = {10 + index}\n{probe}[uplinks.wan]{wan}')
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "multi.toml").write_text(prefix + "".join(links) + "[lan]" + lan)
        (root / "service.py").write_text(SERVICE)
        start = INIT.index('    case "$phase" in')
        end = INIT.index("    esac", start) + len("    esac")
        init = (INIT[:start] + PHASES + INIT[end:]).replace("@EXTERNAL@", "no")
        client = "    ip netns exec client python3 /probe.py"
        init = init.replace(client, CHECK + client)
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("init.sh", init), ("wan0.toml", CONFIG), ("probe.py", PROBE)):
            (root / name).write_text(content)
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=105, check=True, text=True)
        lines = result.stdout.splitlines()

        for line in lines:
            if line.startswith(("VERIFIED ", "TCP_ACCEPT ", "CARRIER_UP ", "ROUNDTRIP ", "PEER ", "NO_NAT_", "CLEAN_MULTI")):
                print(line)
        phases = [line.split()[1:] for line in lines if line.startswith("VERIFIED ")][1:]
        if [row[0] for row in phases] != ["primary", "backup", "restored"] or len({row[1] for row in phases}) != 1:
            raise SystemExit("\n".join(lines[-35:]))
        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_MULTI", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()