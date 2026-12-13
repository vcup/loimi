#!/usr/bin/env python3
"""Offline KVM: saved uplink priorities take effect after serve restarts."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from lan_cold_boot import HARNESS, ROOT, TOKEN, VM_BUILDER, copy_extras, load_vm_builder, pack


from wan_smoke import CONFIG, check_guest_runtime
from multi_wan import AWAIT_ROUTE, INIT, PEER, PROBE

SETTINGS = r"""
import http.client, json, sys

def request(update=None, status=200):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    headers = {"Authorization": "Bearer @TOKEN@", "Content-Type": "application/json"}
    conn.request("PUT" if update else "GET", "/api/v1/wan/config",
                 json.dumps(update) if update else None, headers)
    response = conn.getresponse()
    data = response.read()
    conn.close()
    assert response.status == status, (response.status, data)
    if status == 200:
        return json.loads(data)

phase, slot = sys.argv[1:]
state = request()
old = state["uplinks"]
assert [(u["id"], u["priority"]) for u in old] == [("link0", 10 + int(slot)), ("link1", 11 - int(slot))], old

def check(state, desired):
    assert state["active_uplink"] == "link" + slot, state
    assert state["active_uplinks"] == old and state["uplinks"] == desired, state
    assert state["restart_required"] is (old != desired), state

check(state, old)
if phase != "restored":
    new = [dict(u, priority=p["priority"]) for u, p in zip(old, reversed(old))]
    check(request(dict(expected_uplinks=old, uplinks=new)), new)
    request(dict(expected_uplinks=old, uplinks=old), 409)
    check(request(), new)
    print("SETTINGS", phase, "pending stale=409 active=link" + slot)
else:
    from pathlib import Path
    path = Path("/tmp/network.toml.uplinks.json")
    clients = ["10.14.0.100"]
    weighted = [dict(old[0], weight=1, prefer_clients=clients), dict(old[1], weight=2)]
    check(request(dict(expected_uplinks=old, uplinks=weighted)), weighted)
    check(request(), weighted)
    saved = path.read_bytes()
    assert json.loads(saved) == weighted, saved

    stale = [dict(weighted[0], prefer_clients=[]), weighted[1]]
    duplicate = [weighted[0], dict(weighted[1], prefer_clients=clients)]
    for expected, update, status in ((stale, old, 409), (weighted, duplicate, 400)):
        request(dict(expected_uplinks=expected, uplinks=update), status)
        check(request(), weighted)
        assert path.read_bytes() == saved, status
    print("SETTINGS weighted prefer_clients persisted stale=409 duplicate=400 unchanged")

    probe = dict(tcp="192.0.2.1:8080", failures=3)
    probed = [dict(weighted[0], probe=probe), weighted[1]]
    check(request(dict(expected_uplinks=weighted, uplinks=probed)), probed)
    check(request(), probed)
    saved = path.read_bytes()
    assert json.loads(saved) == probed, saved

    for invalid in (dict(probe, failures=0), dict(probe, tcp="192.0.2.1:0")):
        update = [dict(weighted[0], probe=invalid), weighted[1]]
        request(dict(expected_uplinks=probed, uplinks=update), 400)
        check(request(), probed)
        assert path.read_bytes() == saved, invalid

    check(request(dict(expected_uplinks=probed, uplinks=weighted)), weighted)
    check(request(), weighted)
    assert json.loads(path.read_bytes()) == weighted, weighted
    print("SETTINGS probe persisted threshold=400 endpoint=400 unchanged cleared")
""".replace("@TOKEN@", TOKEN)

SCENARIO = INIT.split("external=@EXTERNAL@", 1)[0] + r"""
for phase in control primary backup restored; do
    config=/multi.toml
    slot=0
    if test "$phase" = control; then config=/control.toml; fi
    if test "$phase" = backup; then slot=1; fi
    loimi serve --config "$config" --start-lan &
    pid=$!
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    python3 /await_route.py "$pid" "$slot"
    ip netns exec client python3 /probe.py "$phase" "$slot"
    if test "$phase" != control; then
        python3 /settings.py "$phase" "$slot"
        if test "$phase" != restored; then
            ip netns exec client python3 /probe.py "pending-$phase" "$slot"
        fi
    fi
    kill "$pid"
    wait "$pid"
    check_clean
done
echo CLEAN_MULTI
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
        for name in ("dhcp_client.py", "dns_server.py", "http_server.py"):
            shutil.copy2(HARNESS / "roles" / name, root / name)
        (root / "peer.py").write_text(PEER)

        (root / "await_route.py").write_text(AWAIT_ROUTE)
        backup = CONFIG.replace("wan0", "wan1").replace("192.0.2.", "192.0.3.")
        prefix, rest = CONFIG.split("[wan]")
        _, lan = rest.split("[lan]")
        links = []
        for index, config in enumerate((CONFIG, backup)):
            wan = config.split("[wan]")[1].split("[lan]")[0]
            links.append(f'[[uplinks]]\nid = "link{index}"\npriority = {10 + index}\n[uplinks.wan]{wan}')
        lan = lan.replace('["wan0"]', '["wan0", "wan1"]')
        (root / "multi.toml").write_text(prefix + "".join(links) + "[lan]" + lan)
        (root / "settings.py").write_text(SETTINGS)
        probe = PROBE.replace('"restored").index', '"restored", "pending-primary", "pending-backup").index')
        control = CONFIG.split("wan_interface =")[0] + "masquerade = false\n"
        (root / "control.toml").write_text(control)
        for name, content in (("init.sh", SCENARIO), ("wan0.toml", CONFIG), ("probe.py", probe)):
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
            if line.startswith(("SETTINGS ", "POLICY ", "ROUNDTRIP ", "PEER ", "NO_NAT_", "CLEAN_MULTI")):
                print(line)
        if not {"NO_RETURN_ROUTE", "NO_NAT_TIMEOUT", "CLEAN_MULTI", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))


if __name__ == "__main__":
    main()