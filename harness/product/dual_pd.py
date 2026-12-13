#!/usr/bin/env python3
"""Two simultaneous IPv6 PD leases and independently routed LAN prefixes in offline KVM."""
import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from ipv6_smoke import ISP as SINGLE_ISP
from lan_cold_boot import HARNESS, ROOT, VM_BUILDER, copy_extras, load_vm_builder, pack
from wan_smoke import CONFIG, check_guest_runtime

INIT = r"""#!/bin/sh
set -eu
while read -r module; do insmod "$module"; done < /modules.list
mkdir -p /var/run
ip link set lo up
for ns in client isp0 isp1; do
    ip netns add "$ns"
    ip -n "$ns" link set lo up
done
ip link add lan0 type veth peer name eth1 netns client
ip addr add 10.14.0.1/24 dev lan0
ip link set lan0 up
ip route add 255.255.255.255/32 dev lan0
ip -n client link set eth1 address 02:00:00:00:14:64 up
for i in 0 1; do
    ip link add wan$i type veth peer name edge netns isp$i
    ip link set wan$i up
    ip -n isp$i link set edge up
    ip -n isp$i -6 addr add 2001:db8:$((i+1))::1/64 dev edge nodad
    ip -n isp$i -6 addr add 2001:db8:ffff::1/128 dev lo
    for lan in 100 200 300; do
        if ip -n isp$i -6 route get 2001:db8:$lan::a; then exit 1; fi
    done
    test -z "$(tc filter show dev wan$i ingress)"
    test -z "$(tc filter show dev wan$i egress)"
done
test -z "$(tc filter show dev lan0 ingress)"
test -z "$(tc filter show dev lan0 egress)"
echo NO_PREINSTALLED_RETURN_OR_FILTERS
ip netns exec isp0 python3 -u /isp0.py &
isp0=$!
ip netns exec isp1 python3 -u /isp1.py &
isp1=$!
loimi serve --config /wan.toml --start-lan &
pid=$!
trap 'kill $pid $isp0 $isp1 2>/dev/null || :' EXIT
python3 -u /verify.py "$pid" "$isp0" "$isp1"
kill "$pid"
wait "$pid"
for dev in lan0 wan0 wan1; do
    test -z "$(tc filter show dev "$dev" ingress)"
    test -z "$(tc filter show dev "$dev" egress)"
done
echo DUAL_PD_OK
"""

VERIFY = r"""
import ipaddress
import json
import os
from pathlib import Path
import subprocess
import sys
import time

def ip(*args, client=False):
    return json.loads(subprocess.check_output(["ip", "-j", "-N",
        *(["-n", "client"] if client else []), "-6", *args]))

def addresses(dev, client=False):
    return [a for link in ip("addr", "show", "dev", dev, "scope", "global", client=client)
            for a in link.get("addr_info", []) if "local" in a]

def observe():
    for pid in sys.argv[1:]:
        os.kill(int(pid), 0)
    routes = ip("route", "show", "default")
    wan = [addresses(f"wan{i}") for i in range(2)]
    lan = addresses("lan0")
    client = addresses("eth1", client=True)
    defaults = ip("route", "show", "default", client=True)
    return routes, wan, lan, client, defaults

def network(id):
    return ipaddress.IPv6Network(f"2001:db8:{id}::/64")

def belongs(entry, id):
    return ipaddress.IPv6Address(entry["local"]) in network(id)

def wait_for(phase, expected, absent, survivor=None):
    deadline = time.monotonic() + 27
    next_probe = 0
    while True:
        if survivor and time.monotonic() >= next_probe:
            udp(phase + "-survivor", [survivor])
            next_probe = time.monotonic() + 1
        routes, wan, lan, client, defaults = state = observe()
        owned = {(r["from"], r["dev"]) for r in routes if "from" in r and r.get("protocol") == "196"}
        sources = {id: [a["local"] for a in client if belongs(a, id) and
                        not a.get("tentative") and not a.get("deprecated") and
                        a.get("preferred_life_time", 0) != 0] for id, _ in expected}
        slaac = all(any(belongs(a, str(i+1)) and a["prefixlen"] == 64 and
                            not a.get("tentative") for a in wan[i]) for i in range(2))
        lease_addrs = [{a["local"] for a in entries if a["prefixlen"] == 128 and
                        not a.get("tentative")} for entries in wan]
        wanted_na = [{f"2001:db8:{i+1}::" + ("456" if id == "300" else "123")
                      for id, link in expected if link == i} for i in range(2)]
        if (slaac and lease_addrs == wanted_na and all(sources.values()) and
            owned == {(str(network(id)), f"wan{i}") for id, i in expected} and
            all(any(a["local"] == f"2001:db8:{id}::1" and a["prefixlen"] == 64 and
                        not a.get("tentative") for a in lan) for id, _ in expected) and
            not any(belongs(a, id) for id in absent for a in lan + client) and
            any(d.get("protocol") == "9" and d.get("dev") == "eth1" for d in defaults)):
            print("PD_STATE", phase, "source_routes", sorted(owned), "client", sources,
                  "WAN IA_NA", wanted_na, "absent", absent)
            return {id: entries[0] for id, entries in sources.items()}
        if time.monotonic() >= deadline:
            raise AssertionError((phase, state, owned, sources, lease_addrs, wanted_na))
        time.sleep(0.2)

def udp(phase, bindings):
    subprocess.run(["ip", "netns", "exec", "client", "python3", "-u", "/client.py",
                    phase, *(f"{isp},{source}" for isp, source in bindings)], check=True)

first = wait_for("initial", [("100", 0), ("200", 1)], ["300"])
udp("initial", [(0, first["100"]), (1, first["200"])])
# Force a missing WAN1 gateway snapshot through its next valid renewal.
Path("/gap1").touch()
Path("/renumber").touch()
deadline = time.monotonic() + 10
while not Path("/renewed1").exists():
    assert time.monotonic() < deadline
    udp("gateway-gap", [(1, first["200"])])
    time.sleep(0.4)
for _ in range(4):
    assert not any(r.get("dev") == "wan1" and r.get("protocol") == "9"
                   for r in ip("route", "show", "default"))
    udp("gateway-gap", [(1, first["200"])])
    time.sleep(0.4)
Path("/gap1").unlink()
renumber = wait_for("renumber", [("300", 0), ("200", 1)], ["100"], (1, first["200"]))
assert first["200"] == renumber["200"]
udp("renumber", [(0, renumber["300"]), (1, renumber["200"])])
# A persistent loss must still retire the route despite repeated valid renewals.
Path("/renewed1").unlink()
Path("/gap1").touch()
deadline = time.monotonic() + 21
while True:
    udp("persistent-gap-survivor", [(0, renumber["300"])])
    routes, wan, lan, client, defaults = observe()
    assert time.monotonic() < deadline, routes
    if (Path("/renewed1").exists() and
        not any(r.get("from") == str(network("200")) for r in routes) and
        not any(belongs(a, "200") for a in lan) and
        not any(belongs(a, "200") and a.get("preferred_life_time") for a in client)):
        assert defaults and any(a["local"] == "2001:db8:2::123" for a in wan[1])
        print("PD_GATEWAY_EXPIRED", routes)
        break
    time.sleep(0.5)
Path("/gap1").unlink()
restored = wait_for("restore", [("300", 0), ("200", 1)], ["100"], (0, renumber["300"]))
udp("restore", [(0, restored["300"]), (1, restored["200"])])
# Withdraw the other ISP, then verify the renumbered line survives independently.
Path("/withdraw1").touch()
withdrawn = wait_for("withdraw-isp1", [("300", 0)], ["100", "200"], (0, renumber["300"]))
assert withdrawn["300"] == renumber["300"]
udp("withdraw-isp1", [(0, withdrawn["300"])])
"""

CLIENT = r"""
from contextlib import ExitStack
import socket
import sys

phase = sys.argv[1]
remote = ("2001:db8:ffff::1", 8000)
with ExitStack() as stack:
    flows = []
    for entry in sys.argv[2:]:
        isp, source = entry.split(",")
        udp = stack.enter_context(socket.socket(socket.AF_INET6, socket.SOCK_DGRAM))
        udp.bind((source, 0))
        udp.settimeout(4)
        token = f"{phase}:{isp}:{udp.getsockname()[1]}"
        udp.sendto(token.encode(), remote)
        flows.append((udp, isp, source, token))
    for udp, isp, source, token in flows:
        observed, peer = udp.recvfrom(256)
        assert peer[:2] == remote and observed.decode() == f"{isp} {source} {token}", (peer, observed)
        print("PD_UDP", phase, "isp", isp, "source", source, "reply", peer[:2])
"""


def isp_script(index):
    # Reuse the single-ISP on-wire DHCPv6/RA responder; each runs in a different namespace.
    # Do not preinstall a return route; the responder learns the requesting router by DHCPv6.
    script = SINGLE_ISP.replace("2001:db8:1::", f"2001:db8:{index+1}::")
    script = script.replace("00030001020000000001", f"0003000102000000000{index+1}")
    script = script.replace('(s.AF_INET, "10.13.0.200"), ', "")
    script = script.replace('sock.sendto(peer[0].encode(), peer)',
                            f'sock.sendto(b"{index} " + peer[0].encode() + b" " + data, peer)')
    if index == 0:
        script = script.replace("2001:db8:200::", "2001:db8:300::")
        script = script.replace('"/withdraw"', '"/never-withdraw0"')
    else:
        script = script.replace("2001:db8:100::", "2001:db8:200::")
        script = script.replace('"/renumber"', '"/never-renumber1"')
        script = script.replace('"/withdraw"', '"/withdraw1"')
        # Withdraw only the default router, not SLAAC, PD or IA_NA.
        script = script.replace("ra.sendto(advert,",
                                'ra.sendto(no_router if os.path.exists("/gap1") and os.path.exists("/renewed1") else advert,')
        script = script.replace("next_ra = 0",
                                'no_router = advert[:6] + bytes(2) + advert[8:]\nnext_ra = 0')
        script = script.replace("dhcp.sendto(response, peer)",
                                'if kind == 5 and os.path.exists("/gap1"):\n'
                                '            ra.sendto(no_router, ("ff02::1", 0, 0, index))\n'
                                '            open("/renewed1", "w").close()\n'
                                '        dhcp.sendto(response, peer)')
    script = script.replace('print("DHCPv6", kind, peer, list(opts))',
                            f'print("DHCPv6 isp{index}", kind, peer, list(opts))')
    return script.replace("dhcp.sendto(response, peer)",
                          "dhcp.sendto(response, peer)\n"
                          f'        print("PD_WIRE isp{index}", kind, network, lifetime.hex())')


def config():
    prefix, rest = CONFIG.split("[wan]")
    wan, lan = rest.split("[lan]")
    links = []
    for i in range(2):
        link = wan.replace("wan0", f"wan{i}").replace("192.0.2.", f"192.0.{2+i}.")
        links.append(f'[[uplinks]]\nid = "isp{i}"\npriority = {10+i}\nweight = {1+i}\n'
                     f'[uplinks.wan]\nipv6 = true{link}')
    return prefix + "".join(links) + "[lan]" + lan.replace('["wan0"]', '["wan0", "wan1"]')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/loimi")
    parser.add_argument("--kernel", type=Path, default=Path(f"/usr/lib/modules/{os.uname().release}/vmlinuz"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        work = Path(tmp)
        empty = work / "empty"
        empty.mkdir()
        subprocess.run([sys.executable, str(VM_BUILDER), "--root", str(empty),
                        "--output", str(work / "base.img"), "--keep-rootfs",
                        "--init-c", str(HARNESS / "poweroff.c")], check=True, timeout=90)
        root = work / "rootfs"
        binary = Path(shutil.copy2(args.binary, work / "loimi"))
        with binary.open("rb") as source:
            print("CANDIDATE", args.binary, hashlib.file_digest(source, "sha256").hexdigest(), flush=True)
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount", "tc")]
        copy_extras(root, [*extras, binary], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth", "sch_ingress", "cls_bpf"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name, content in (("init.sh", INIT), ("wan.toml", config()), ("isp0.py", isp_script(0)),
                              ("isp1.py", isp_script(1)), ("verify.py", VERIFY), ("client.py", CLIENT)):
            (root / name).write_text(content)
        check_guest_runtime(root)
        image = work / "dual-pd.img"
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120, text=True)
        print(result.stdout, end="")
        if result.returncode or not {"NO_PREINSTALLED_RETURN_OR_FILTERS", "DUAL_PD_OK",
                                     "LOIMI_VM_RESULT=0"}.issubset(result.stdout.splitlines()):
            raise SystemExit("Dual-ISP PD validation failed")


if __name__ == "__main__":
    main()
