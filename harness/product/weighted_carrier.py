#!/usr/bin/env python3
"""Exercise weighted WAN carrier loss and recovery in an offline KVM guest."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from active_wan import INIT as ACTIVE_INIT, PROBE as CONTROL_PROBE
from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack
from multi_wan import PEER
from wan_smoke import CONFIG, check_guest_runtime

INIT = ACTIVE_INIT.split("for phase in control active; do")[0] + """
loimi serve --config /control.toml --start-lan &
control=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /control.py control
kill "$control"
wait "$control"
check_clean

loimi serve --config /active.toml --start-lan &
pid=$!
ip -n client -4 addr flush dev eth1 scope global
ip -n client -4 route flush dev eth1
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for stage in both one zero restored; do
    case "$stage" in
        one) ip -n router0 link set edge down ;;
        zero) ip -n router1 link set edge down ;;
        restored) for i in 0 1; do ip -n router$i link set edge up; done ;;
    esac
    python3 /status.py "$stage" "$pid"
    ip netns exec client python3 /probe.py "$stage"
    kill -0 "$pid"
    echo VERIFIED "$stage" "$pid"
done
kill "$pid"
wait "$pid"
check_clean
echo CLEAN_CARRIER
"""

STATUS = r"""
import http.client, json, os, subprocess, sys, time
from pathlib import Path

stage, pid = sys.argv[1:]
expected = {"both": (0, 1), "one": (1,), "zero": (), "restored": (0, 1)}[stage]
expected_ids = [f"link{i}" for i in expected]
carriers = [int(Path(f"/sys/class/net/wan{i}/carrier").read_text()) for i in range(2)]
assert carriers == [int(i in expected) for i in range(2)], (stage, carriers)
for i in range(2):
    link = json.loads(subprocess.check_output(["ip", "-j", "link", "show", f"wan{i}"]))[0]
    assert "UP" in link["flags"], link

deadline = time.monotonic() + 10
while True:
    os.kill(int(pid), 0)
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    try:
        conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
        response = conn.getresponse()
        assert response.status == 200, response.status
        state = json.load(response)
    finally:
        conn.close()
    routes = json.loads(subprocess.check_output(["ip", "-j", "-4", "route", "show", "default"]))
    if len(expected) == 2:
        valid_route = len(routes) == 1 and {
            (hop["dev"], hop["gateway"], hop["weight"]) for hop in routes[0].get("nexthops", [])
            if "linkdown" not in hop.get("flags", [])
        } == {("wan0", "192.0.2.1", 1), ("wan1", "192.0.3.1", 2)}
    elif expected:
        valid_route = len(routes) == 1 and routes[0].get("dev") == "wan1" and routes[0].get("gateway") == "192.0.3.1"
    else:
        valid_route = not routes
    if valid_route and sorted(state["active_uplink_ids"]) == expected_ids and state["offline"] is (not expected):
        print("STATUS", stage, "carrier", carriers, "active", expected_ids, "routes", routes)
        break
    if time.monotonic() >= deadline:
        raise AssertionError((stage, carriers, routes, state))
    time.sleep(0.1)
"""

PROBE = r"""
import ctypes as ct
import os, socket, struct, sys
from contextlib import ExitStack

stage = sys.argv[1]
address, destination = "10.13.0.200", 9000
inside, count = "10.14.0.100", 32
base = {"both": 25000, "one": 26000, "zero": 27000, "restored": 28000}[stage]

if stage == "zero":
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.bind((inside, base))
        udp.settimeout(2)
        udp.sendto(b"zero", (address, destination))
        try:
            raise AssertionError(udp.recv(512))
        except TimeoutError:
            print("OFFLINE_UDP_TIMEOUT")
            sys.exit(0)

bpf = ct.CDLL("libbpf.so.1")
with ExitStack() as stack:
    maps = {b"forward": [], b"reverse": []}
    mid = ct.c_uint()
    while bpf.bpf_map_get_next_id(mid, ct.byref(mid)) == 0:
        fd = bpf.bpf_map_get_fd_by_id(mid)
        assert fd >= 0, mid.value
        stack.callback(os.close, fd)
        info = ct.create_string_buffer(256)
        size = ct.c_uint(len(info))
        assert bpf.bpf_obj_get_info_by_fd(fd, info, ct.byref(size)) == 0
        name = info.raw[24:40].rstrip(b"\0")
        if name in maps:
            assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
            maps[name].append(fd)
    assert all(maps.values()), maps

    def lookup(name, key, size):
        found = []
        for fd in maps[name]:
            value = ct.create_string_buffer(size)
            if bpf.bpf_map_lookup_elem(fd, key, value) == 0:
                found.append(value.raw)
        assert len(found) == 1, (name, key, found)
        return found[0]

    flows = []
    for port in range(base, base + count):
        udp = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        udp.bind((inside, port))
        udp.connect((address, destination))
        udp.settimeout(3)
        udp.send(f"{stage}-{port}".encode())
        flows.append(udp)

    counts = [0, 0]
    for udp in flows:
        host, local = udp.getsockname()
        reply = udp.recv(512).decode()
        token, slot, peer, translated = reply.split()
        assert token == f"{stage}-{local}" and slot in ("0", "1"), reply
        slot = int(slot)
        assert peer == f"192.0.{2+slot}.2" and 0 < int(translated) <= 65535, reply
        # Match the wire tuple reported by the actual UDP peer in both ownct maps.
        target = socket.inet_aton(address)
        tail = struct.pack("!H", destination) + struct.pack("=I", 17)
        key = socket.inet_aton(host) + target + struct.pack("!H", local) + tail
        mapped = lookup(b"forward", key, 2)
        assert mapped == struct.pack("!H", int(translated)), reply
        wire = socket.inet_aton(peer) + target + mapped + tail
        assert lookup(b"reverse", wire, 24)[:16] == key, reply
        counts[slot] += 1
    assert (counts == [0, count] if stage == "one" else all(counts)), (stage, counts)
    print("ROUNDTRIP", stage, "wan0/wan1", counts, "ownct matched", count)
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
        for name in ("dhcp_client.py", "dns_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)

        prefix, rest = CONFIG.split("[wan]")
        wan, lan = rest.split("[lan]")
        links = []
        for index, weight in enumerate((1, 2)):
            link = wan.replace("wan0", f"wan{index}").replace("192.0.2.", f"192.0.{2+index}.")
            links.append(f'[[uplinks]]\nid = "link{index}"\npriority = {10 + index}\nweight = {weight}\n[uplinks.wan]{link}')
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        files = {
            "active.toml": prefix + "".join(links) + "[lan]" + lan,
            "control.toml": control,
            "control.py": CONTROL_PROBE,
            "init.sh": INIT,
            "peer.py": PEER,
            "probe.py": PROBE,
            "status.py": STATUS.replace("@TOKEN@", TOKEN),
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
    for line in lines:
        if line.startswith(("STATUS ", "VERIFIED ", "ROUNDTRIP ", "NO_NAT_", "NO_RETURN_ROUTE",
                            "OFFLINE_UDP_TIMEOUT", "CLEAN_CARRIER")):
            print(line)
    verified = [line.split()[1:] for line in lines if line.startswith("VERIFIED ")]
    required = {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "OFFLINE_UDP_TIMEOUT", "CLEAN_CARRIER", "LOIMI_VM_RESULT=0"}
    if any(line.startswith("PEER ") and " zero " in line for line in lines):
        raise SystemExit("offline UDP reached an upstream peer")
    if (not required.issubset(lines) or [stage for stage, _ in verified] != ["both", "one", "zero", "restored"]
            or len({pid for _, pid in verified}) != 1):
        raise SystemExit("\n".join(lines[-36:]))


if __name__ == "__main__":
    main()
