#!/usr/bin/env python3
"""Real WAN governance, forwarding, and persistence in a KVM guest."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from active_wan import INIT as TOPOLOGY, PROBE as CONTROL_PROBE
from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from multi_wan import PEER
from wan_smoke import CONFIG, check_guest_runtime
from weighted_carrier import PROBE

INIT = TOPOLOGY.split("for phase in control active; do")[0] + r"""
loimi serve --config /control.kdl --start-lan &
p=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /control.py control
kill "$p"
wait "$p"
check_clean
for scope in sim outlet group; do
    loimi -c /active.kdl quota add "$scope" 1 --soft 32000 --hard 50000
done
loimi serve --config /active.kdl --start-lan &
p=$!
ip -n client -4 addr flush dev eth1 scope global
ip -n client -4 route flush dev eth1
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /scenario.py "$p"
kill "$p"
wait "$p"
check_clean
loimi serve --config /active.kdl --start-lan &
next=$!
python3 /scenario.py "$next" restart
kill "$next"
wait "$next"
check_clean
echo POLICY_CLEAN
"""

SCENARIO = r"""
import http.client, json, os, subprocess, sys, time
from pathlib import Path

pid = int(sys.argv[1])

def request(path, payload=None):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    try:
        conn.request("GET" if payload is None else "POST", path,
                     None if payload is None else json.dumps(payload),
                     {"Authorization": "Bearer @TOKEN@", "Content-Type": "application/json"})
        reply = conn.getresponse()
        body = json.load(reply)
        assert reply.status == 200, (reply.status, body)
        return body
    finally:
        conn.close()

def maintenance(op, **fields):
    return request("/api/v1/governance/maintenance", dict(op=op, **fields))["windows"][0]["id"]

def step(stage, expected, reasons, probe=None):
    cutoff = time.monotonic() + 10
    while True:
        os.kill(pid, 0)
        try:
            state = request("/api/v1/wan/status")
        except (OSError, http.client.HTTPException):
            state = {}
        routes = json.loads(subprocess.check_output(["ip", "-j", "-4", "route", "show", "default"]))
        ids = [f"link{i}" for i in expected]
        hop = lambda i: (f"wan{i}", f"192.0.{2+i}.1")
        valid = (not routes if not expected else len(routes) == 1 and (
            (routes[0].get("dev"), routes[0].get("gateway")) == hop(expected[0]) if len(expected) == 1
            else {(h["dev"], h["gateway"], h["weight"]) for h in routes[0].get("nexthops", [])}
            == {hop(i) + (i+1,) for i in expected}))
        seen = {row["id"]: row["reason"] for row in state.get("uplink_status", [])}
        if valid and sorted(state.get("active_uplink_ids", [])) == ids and state.get("offline") is (not expected) and reasons.items() <= seen.items():
            assert [Path(f"/sys/class/net/wan{i}/carrier").read_text().strip() for i in (0, 1)] == ["1", "1"]
            print("POLICY_STATUS", stage, pid, seen, routes, flush=True)
            break
        assert time.monotonic() < cutoff, (stage, state, routes)
        time.sleep(0.1)
    if probe:
        subprocess.run(["ip", "netns", "exec", "client", "python3", "/probe.py", probe], check=True)

if len(sys.argv) == 3:
    step("restart", (1,), {"link0": "quota_limit"}, "restart")
else:
    step("both", (0, 1), {}, "both")
    window0 = maintenance("request", line=100, cost_cents=0)
    step("maintenance", (1,), {"link0": "maintenance"}, "one")
    status = json.loads(subprocess.check_output([
        "loimi", "-c", "/active.kdl", "maintenance", "status", "-o", "json",
    ]))
    assert any(w["id"] == window0 and w["line"] == 100 and w["phase"] == "requested"
               for w in status["windows"]), status
    maintenance("cancel", id=window0)
    step("restored", (0, 1), {}, "restored")
    window1 = maintenance("request", line=200, cost_cents=0)
    step("budget", (0,), {"link1": "maintenance"})
    subprocess.run(["ip", "netns", "exec", "client", "python3", "/burst.py"], check=True)
    step("zero", (), {"link0": "quota_limit", "link1": "maintenance"}, "zero")
    maintenance("cancel", id=window1)
    step("capped", (1,), {"link0": "quota_limit"}, "capped")
"""

BURST = r"""
import socket

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind(("10.14.0.100", 29100))
    sock.connect(("10.13.0.200", 9000))
    sock.settimeout(0.5)
    replies = 0
    for i in range(96):
        payload = f"burst-{i}-".encode().ljust(480, b"-")
        sock.send(payload)
        try:
            reply = sock.recv(1024)
        except (TimeoutError, ConnectionRefusedError):
            break
        assert reply.startswith(payload + b" 0 192.0.2.2 "), reply
        replies += 1
    assert replies >= 40, replies
    print("BURST_REAL_REPLIES", replies)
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
        extras = [Path(shutil.which(name)) for name in ("ip", "insmod", "mount")]
        copy_extras(root, [*extras, work / "loimi"], load_vm_builder())
        modules = subprocess.check_output(["modprobe", "--show-depends", "--ignore-install", "-a",
                                           "veth"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        prefix, rest = CONFIG.split("wan {")
        wan, lan = rest.split("lan {")
        links = []
        for i in (0, 1):
            link = wan.replace("wan0", f"wan{i}").replace("192.0.2.", f"192.0.{2+i}.")
            quota = "quota { sim 1; outlet 1; group 1; }\n" if i == 0 else ""
            links.append(f'uplink "link{i}" {{\npriority {10+i}\nweight {1+i}\n'
                         f'maintenance-line {(i+1)*100}\n{quota}wan {{{link}}}\n')
        probe = PROBE.replace('"one": 26000,', '"one": 26000, "capped": 31000, "restart": 32000,')
        probe = probe.replace('if stage == "one" else', 'if stage in {"one", "capped", "restart"} else')
        files = {
            "active.kdl": prefix + "".join(links) + "lan {" + lan.replace('wan-interface "wan0"', 'wan-interface "wan0"\nwan-interface "wan1"'),
            "control.kdl": CONFIG.split("wan-interface ")[0] + "masquerade #false\n}\n",
            "burst.py": BURST, "control.py": CONTROL_PROBE, "init.sh": INIT,
            "peer.py": PEER, "probe.py": probe, "scenario.py": SCENARIO.replace("@TOKEN@", TOKEN),
        }
        for name, content in files.items():
            (root / name).write_text(content)
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=65, check=True, text=True)

    lines = result.stdout.splitlines()
    prefixes = ("POLICY_", "ROUNDTRIP ", "NO_NAT_", "NO_RETURN_ROUTE", "OFFLINE_UDP_TIMEOUT", "BURST_REAL_REPLIES")
    print("\n".join(line for line in lines if line.startswith(prefixes)))
    required = {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "OFFLINE_UDP_TIMEOUT", "POLICY_CLEAN", "LOIMI_VM_RESULT=0"}
    markers = [line.split()[:3] for line in lines if line.startswith("POLICY_STATUS ")]
    if not required.issubset(lines) or [row[1] for row in markers] != ["both", "maintenance", "restored", "budget", "zero", "capped", "restart"] or len({row[2] for row in markers[:-1]}) != 1 or markers[-1][2] == markers[0][2] or any(line.startswith("PEER ") and " zero " in line for line in lines):
        raise SystemExit("\n".join(lines[-40:]))


if __name__ == "__main__":
    main()
