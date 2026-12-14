#!/usr/bin/env python3
"""Exercise ownct crash recovery and foreign link coexistence inside KVM."""

import subprocess
from types import SimpleNamespace

import wan_smoke as wan


GUEST = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client
import ctypes as ct
from pathlib import Path
import json
import os
import signal
import struct
import subprocess as sp
import time


import tcx


def filters():
    return tuple(tcx.programs("wan0", point) for point in tcx.HOOK)


def pair():
    result = []
    for ids in filters():
        assert len(ids) <= 1, ids
        result.append(ids[0] if ids else None)
    return tuple(result)


def start():
    return sp.Popen(['loimi', 'serve', '--config', '/wan.toml', '--start-lan'])


def traffic():
    sp.run(['ip', 'netns', 'exec', 'client', 'python3', '-c',
            "import urllib.request, json; "
            "assert json.load(urllib.request.urlopen('http://10.13.0.200:8080/peer', "
            "timeout=4))['peer'] == '192.0.2.2'"], check=True)


def wait_pair(proc, old=(None, None)):
    for _ in range(100):
        assert proc.poll() is None, proc.returncode
        current = pair()
        if all(after is not None and after != before for after, before in zip(current, old)):
            return current
        time.sleep(0.1)
    raise AssertionError(('no new ownct pair', old, filters()))


first = start()
old = wait_pair(first)
sp.run(['ip', 'netns', 'exec', 'client', 'python3', '/dhcp_client.py',
        '--interface', 'eth1', '--mac', '02:00:00:00:14:64', '--timeout', '12',
        '--apply'], check=True)
traffic()
first.kill()
assert first.wait(timeout=5) == -signal.SIGKILL
assert pair() == (None, None), (old, pair())
second = start()
fresh = wait_pair(second, old)
traffic()
print('RECOVERY_REPLACED', old, fresh, flush=True)

second.kill()
assert second.wait(timeout=5) == -signal.SIGKILL
assert pair() == (None, None)

# Same-name foreign programs return TCX_NEXT so subsequent programs can run.
import socket
code = ct.create_string_buffer(struct.pack("=BBhiBBhi", 0xb7, 0, 0, -1, 0x95, 0, 0, 0))
license_buf = ct.create_string_buffer(b"GPL")
links = []
for hook, name in zip(tcx.HOOK.values(), (b"ownct_in", b"ownct_out")):
    attr = struct.pack("=IIQQ24x16s4xI", 3, 2, ct.addressof(code), ct.addressof(license_buf),
                       name, hook)
    for _ in range(2):
        fd = tcx.call(5, attr)  # BPF_PROG_LOAD
        links.append(tcx.call(28, struct.pack("=IIII", fd, socket.if_nametoindex("wan0"), hook, 0)))
        os.close(fd)


def chains():
    return tuple(tcx.attachments("wan0", point) for point in tcx.HOOK)


def api(direction, payload=None, status=200):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=8)
    conn.request("PUT" if payload else "GET", "/api/v1/lan/tcx-chains",
                 json.dumps(payload) if payload else None,
                 {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
    response = conn.getresponse()
    body = response.read()
    conn.close()
    assert response.status == status, (response.status, body)
    if status == 409:
        return
    chain, = [c for c in json.loads(body)["chains"]
              if c["interface"] == "wan0" and c["direction"] == direction]
    entries = chain["entries"]
    assert [(e["program_id"], e["link_id"]) for e in entries] == tcx.attachments("wan0", direction), chain
    assert isinstance(chain["revision"], str) and chain["revision"], chain
    return chain


def move_middle():
    maps = set(tcx.map_ids())
    for i, direction in enumerate(tcx.HOOK):
        before = chains()
        chain = api(direction)
        assert [e["owned"] for e in chain["entries"]] == [True, False, False], chain
        request = dict(interface="wan0", direction=direction, revision=chain["revision"], position=1)
        moved = api(direction, request)
        assert [e["owned"] for e in moved["entries"]] == [False, True, False], moved
        assert moved["revision"] != chain["revision"], moved
        after = chains()
        assert after[i][::2] == foreign[i] and after[1-i] == before[1-i], (before, after)
        api(direction, dict(request, position=0), status=409)
        assert chains() == after and api(direction) == moved, moved
        assert set(tcx.map_ids()) == maps, maps
        traffic()
        print("RECOVERY_MIDDLE", direction, after[i], flush=True)


foreign = chains()
assert all(len(row) == 2 and all(map(all, row)) for row in foreign), foreign
for order in ("last", "first"):
    if order == "first":
        config = Path("/wan.toml")
        config.write_text(config.read_text().replace("[lan]", '[lan]\ntcx_order = "first"'))
    proc = start()
    for _ in range(100):
        assert proc.poll() is None, proc.returncode
        current = chains()
        if all(len(row) == 3 for row in current):
            break
        time.sleep(0.1)
    else:
        raise AssertionError((order, current))
    for row, original in zip(current, foreign):
        assert (row[:-1] if order == "last" else row[1:]) == original, (order, row, original)
    traffic()
    if order == "last":
        proc.kill()
        assert proc.wait(timeout=5) == -signal.SIGKILL
    else:
        move_middle()
        proc.terminate()
        assert proc.wait(timeout=10) == 0
    assert chains() == foreign, (foreign, chains())
    print("RECOVERY_COEXIST", order, current, flush=True)

for link in links:
    os.close(link)
assert pair() == (None, None)
third = start()
wait_pair(third, fresh)
traffic()
third.terminate()
assert third.wait(timeout=10) == 0
assert filters() == ([], []), filters()
assert not list(Path('/run/loimi-ownct').glob('*.json'))
assert Path('/proc/sys/net/ipv4/ip_forward').read_text().strip() == '0'
routes = sp.check_output(['ip', 'route', 'show', 'default'])
assert not routes, routes
print('RECOVERY_CLEAN', flush=True)
"""


def run(command, **kwargs):
    result = subprocess.run(command, **kwargs)
    if command[0] == 'qemu-system-x86_64':
        lines = result.stdout.splitlines()
        for prefix in ('RECOVERY_REPLACED ', 'RECOVERY_COEXIST last ',
                       'RECOVERY_COEXIST first ', 'RECOVERY_MIDDLE ingress ',
                       'RECOVERY_MIDDLE egress ', 'RECOVERY_CLEAN',
                       'LOIMI_VM_RESULT=0'):
            if not any(line.startswith(prefix) for line in lines):
                raise SystemExit('\n'.join(lines[-80:]))
        print('\n'.join(line for line in lines if line.startswith('RECOVERY_')))
        # wan.main provides the guest image builder; its static-WAN assertions
        # belong to a different test, so finish after validating our own output.
        raise SystemExit(0)
    return result


if __name__ == '__main__':
    wan.subprocess = SimpleNamespace(run=run, check_output=subprocess.check_output,
                                     DEVNULL=subprocess.DEVNULL, PIPE=subprocess.PIPE)
    wan.PROBE = GUEST
    wan.INIT = wan.INIT.split('loimi serve --config /control.toml')[0] + 'python3 /probe.py\n'
    wan.main()