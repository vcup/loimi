#!/usr/bin/env python3
"""Offline KVM: weighted WAN health through two links to one TCP endpoint."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from active_wan import PROBE as CONTROL
from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from multi_wan import PEER
from same_subnet import INIT as TOPOLOGY, PROBE as ACTIVE_PROBE, substitute
from wan_smoke import CONFIG, check_guest_runtime

INIT = TOPOLOGY.split("for phase in control active; do")[0] + """
for phase in control active; do
    if test "$phase" = active; then
        ip netns exec router0 python3 /service.py 0 initial &
        first=$!
        ip netns exec router1 python3 /service.py 1 initial &
        second=$!
    fi
    loimi serve --config "/$phase.kdl" --start-lan &
    pid=$!
    ip -n client -4 addr flush dev eth1 scope global
    ip -n client -4 route flush dev eth1
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    if test "$phase" = control; then
        ip netns exec client python3 /control.py control
    else
        for stage in healthy degraded restored; do
            case "$stage" in
                degraded)
                    kill "$first"
                    wait "$first" || test "$?" = 143
                    rm /tcp-initial-1
                    ;;
                restored)
                    rm /tcp-initial-1
                    ip netns exec router0 python3 /service.py 0 restored &
                    first=$!
                    ;;
            esac
            kill -0 "$second"
            echo CHECKING "$stage"
            python3 /status.py "$stage" "$pid"
            ip netns exec client python3 /probe.py "$stage"
            kill -0 "$pid"
            echo VERIFIED "$stage" "$pid"
        done
        kill "$first" "$second"
    fi
    kill "$pid"
    wait "$pid"
    check_clean
    test -z "$(ip route show exact 192.0.2.1/32)"
done
ip route add 192.0.2.1/32 dev wan0 metric 55
before=$(ip route show exact 192.0.2.1/32)
# An external probe host route is preserved; the gateway stays up and skips
# only its own probe-host route instead of refusing startup.
loimi serve --config /active.kdl --start-lan 2>/conflict &
pid=$!
python3 /probe_route.py "$pid"
test "$before" = "$(ip route show exact 192.0.2.1/32)"
kill -0 "$pid"
kill "$pid"
wait "$pid"
python3 -c 'assert "existing probe route" not in open("/conflict").read()'
ip route del 192.0.2.1/32 dev wan0 metric 55
check_clean
echo CLEAN_HEALTH
"""

SERVICE = r"""
import socket, sys
from pathlib import Path

slot, generation = sys.argv[1:]
expected = f"192.0.2.{2 + int(slot)}"
marker = Path(f"/tcp-{generation}-{slot}")
with socket.create_server(("192.0.2.1", 8080)) as listener:
    while True:
        conn, (host, _) = listener.accept()
        conn.close()
        if host != expected:
            print("WRONG_TCP_PATH", slot, host, "expected", expected, flush=True)
        elif not marker.exists():
            print("TCP_PATH", generation, slot, host, flush=True)
            marker.touch()
"""

PROBE_ROUTE = r"""
import http.client, json, os, subprocess, sys, time

pid = int(sys.argv[1])
show = ["ip", "-j", "-4", "route", "show", "exact", "192.0.2.1/32"]

def check():
    os.kill(pid, 0)
    routes = json.loads(subprocess.check_output(show))
    assert len(routes) == 1, routes
    route = routes[0]
    assert (route.get("dst"), route.get("dev"), route.get("metric")) == (
        "192.0.2.1", "wan0", 55), route
    return route

deadline = time.monotonic() + 15
state = None
while time.monotonic() < deadline:
    check()
    try:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
        response = conn.getresponse()
        state = json.load(response)
        conn.close()
        if response.status == 200:
            rows = [row["id"] for row in state["uplink_status"]]
            assert sorted(rows) == ["link0", "link1"], state
            print("PROBE_ROUTE_STAYS_UP", state["active_uplink_ids"], state["uplink_status"], flush=True)
            break
    except (OSError, http.client.HTTPException):
        pass
    time.sleep(0.1)
else:
    raise AssertionError("gateway did not stay up with an external probe route")

# Stay up through monitor cycles even though no probe service is listening and
# the probe host route was not installed by Loimi.
time.sleep(4)
check()
conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
response = conn.getresponse()
after = json.load(response)
conn.close()
assert response.status == 200 and len(after["uplink_status"]) == 2, after
print("PROBE_ROUTE_MONITOR_OK", after["active_uplink_ids"], after["offline"], flush=True)
""".replace("@TOKEN@", TOKEN)

STATUS = r"""
import http.client, json, os, subprocess, sys, time
from pathlib import Path

stage, pid = sys.argv[1:]
expected = ["link1"] if stage == "degraded" else ["link0", "link1"]
markers = [Path("/tcp-initial-1")]
if stage != "degraded":
    generation = "initial" if stage == "healthy" else "restored"
    markers.append(Path(f"/tcp-{generation}-0"))
deadline = time.monotonic() + 12
while True:
    os.kill(int(pid), 0)
    carriers = [Path(f"/sys/class/net/wan{i}/carrier").read_text().strip() for i in range(2)]
    assert carriers == ["1", "1"], (stage, carriers)
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    try:
        conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
        response = conn.getresponse()
        assert response.status == 200, response.status
        state = json.load(response)
    finally:
        conn.close()
    routes = json.loads(subprocess.check_output(["ip", "-j", "-4", "route", "show", "default"]))
    route = routes[0] if len(routes) == 1 else {}
    if stage == "degraded":
        valid_route = route.get("dev") == "wan1" and route.get("gateway") == "192.0.2.1"
    else:
        valid_route = {(hop["dev"], hop["gateway"], hop["weight"])
                       for hop in route.get("nexthops", [])
                       if "linkdown" not in hop.get("flags", [])} == {
                           ("wan0", "192.0.2.1", 1), ("wan1", "192.0.2.1", 2)}
    missing = [str(marker) for marker in markers if not marker.exists()]
    if (valid_route and not missing and sorted(state["active_uplink_ids"]) == expected
            and state["offline"] is False):
        print("STATUS", stage, "carrier", carriers, "active", expected, "routes", routes, flush=True)
        break
    if time.monotonic() >= deadline:
        raise AssertionError((stage, expected, carriers, routes, missing, state["active_uplink_ids"]))
    time.sleep(0.1)

target = "192.0.2.1/32"
show = ["ip", "-j", "-4", "route", "show", "exact", target]
probe, = json.loads(subprocess.check_output(show))
assert sorted(h["dev"] for h in probe["nexthops"]) == ["wan0", "wan1"], probe
if stage == "degraded":
    subprocess.run(["ip", "-4", "route", "del", target], check=True)
    deadline = time.monotonic() + 8
    while True:
        current = json.loads(subprocess.check_output(show))
        if time.monotonic() > deadline:
            raise AssertionError(("probe route not restored within 8s", probe, current))
        if current == [probe]:
            print("STATUS probe route restored", current, flush=True)
            break
        time.sleep(0.1)
"""

PROBE = substitute(ACTIVE_PROBE, "flows = []",
                   'stage = sys.argv[1]\nbase = {"healthy": 25000, "degraded": 26000, "restored": 27000}[stage]\nflows = []')
PROBE = substitute(PROBE, "range(25000, 25064)", "range(base, base + 64)")
PROBE = substitute(PROBE, "assert all(counts), counts",
                   'assert (counts == [0, 64] if stage == "degraded" else all(counts)), (stage, counts)')
PROBE = substitute(PROBE, 'print("ROUNDTRIP", epoch', 'print("ROUNDTRIP", stage, epoch')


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
                                           "veth"], text=True)
        with (root / "modules.list").open("w") as manifest:
            for line in modules.splitlines():
                if line.startswith("insmod "):
                    path = Path(line.split()[1])
                    shutil.copy2(path, root / path.name)
                    print("/" + path.name, file=manifest)
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        for name, content in (("init.sh", INIT), ("peer.py", PEER), ("control.py", CONTROL),
                              ("service.py", SERVICE), ("status.py", STATUS.replace("@TOKEN@", TOKEN)),
                              ("probe.py", PROBE), ("probe_route.py", PROBE_ROUTE)):
            (root / name).write_text(content)

        prefix, rest = CONFIG.split("wan {")
        wan, lan = rest.split("lan {")
        links = []
        for index, weight in enumerate((1, 2)):
            link = wan.replace("wan0", f"wan{index}").replace("192.0.2.2/24", f"192.0.2.{2 + index}/24")
            links.append(f'uplink "link{index}" {{\npriority {10 + index}\nweight {weight}\n'
                         'probe { tcp "192.0.2.1:8080"; failures 2; }\n'
                         f"wan {{{link}}}\n")
        lan = lan.replace('wan-interface "wan0"', 'wan-interface "wan0"\nwan-interface "wan1"')
        (root / "active.kdl").write_text(prefix + "".join(links) + "lan {" + lan)
        (root / "control.kdl").write_text(CONFIG.split("wan-interface ")[0] + "masquerade #false\n}\n")
        check_guest_runtime(root)
        pack(root, image)
        result = subprocess.run([
            "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "768",
            "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio",
            "-nic", "none", "-no-reboot", "-kernel", str(args.kernel), "-initrd", str(image),
            "-append", "console=ttyS0 panic=1",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=75, check=True, text=True)
        output = result.stdout.splitlines()
        for line in output:
            if line.startswith(("CHECKING ", "TCP_PATH ", "WRONG_TCP_PATH ", "STATUS ", "VERIFIED ",
                                "ROUNDTRIP ", "NO_NAT_", "NO_RETURN_ROUTE", "CLEAN_HEALTH",
                                "PROBE_ROUTE_")):
                print(line, flush=True)
        required = {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_HEALTH", "LOIMI_VM_RESULT=0",
                    "PROBE_ROUTE_STAYS_UP", "PROBE_ROUTE_MONITOR_OK"}
        if not required.issubset(output) or any(line.startswith("WRONG_TCP_PATH ") for line in output):
            raise SystemExit("\n".join(output[-35:]))


if __name__ == "__main__":
    main()
