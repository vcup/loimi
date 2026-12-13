#!/usr/bin/env python3
"""Exercise ownct crash recovery and foreign slot refusal inside KVM."""

import subprocess
from types import SimpleNamespace

import wan_smoke as wan


GUEST = r"""
import ctypes as ct
from pathlib import Path
import json
import os
import signal
import struct
import subprocess as sp
import time


def filters():
    return tuple(json.loads(sp.check_output([
        'tc', '-j', 'filter', 'show', 'dev', 'wan0', point,
    ])) for point in ('ingress', 'egress'))


def pair():
    return tuple(next((row['options']['prog']['id'] for row in rows
                       if row.get('pref') == 42420 and 'prog' in row.get('options', {})), None)
                 for rows in filters())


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
assert pair() == old, (old, pair())
second = start()
fresh = wait_pair(second, old)
traffic()
print('RECOVERY_REPLACED', old, fresh, flush=True)

# Replace one proven product slot with a newly loaded same-name foreign program.
# Leave the other slot and the product's journal intact to test a stale claim.
second.kill()
assert second.wait(timeout=5) == -signal.SIGKILL
assert pair() == fresh

class Hook(ct.Structure):
    _fields_ = [('size', ct.c_size_t), ('index', ct.c_int),
                ('point', ct.c_uint), ('parent', ct.c_uint)]

class Options(ct.Structure):
    _fields_ = [('size', ct.c_size_t), ('fd', ct.c_int), ('flags', ct.c_uint),
                ('id', ct.c_uint), ('handle', ct.c_uint), ('priority', ct.c_uint)]

bpf = ct.CDLL('libbpf.so.1', use_errno=True)
bpf.bpf_prog_load.argtypes = [ct.c_int, ct.c_char_p, ct.c_char_p, ct.c_void_p,
                             ct.c_size_t, ct.c_void_p]
code = ct.create_string_buffer(struct.pack('=BBhiBBhi', 0xb7, 0, 0, 0, 0x95, 0, 0, 0))
fd = bpf.bpf_prog_load(3, b'ownct_in', b'GPL', code, 2, None)
assert fd >= 0, (fd, ct.get_errno())
import socket
hook = Hook(ct.sizeof(Hook), socket.if_nametoindex('wan0'), 1, 0)
opts = Options(ct.sizeof(Options), fd, 1, 0, 0x10ad, 42420)
assert bpf.bpf_tc_attach(ct.byref(hook), ct.byref(opts)) == 0
os.close(fd)
foreign = pair()
assert foreign == (opts.id, fresh[1]) and foreign[0] != fresh[0], foreign
before = filters()
refused = sp.run(['loimi', 'serve', '--config', '/wan.toml', '--start-lan'],
                 stdout=sp.PIPE, stderr=sp.STDOUT, text=True, timeout=10)
assert refused.returncode != 0 and 'foreign tc program' in refused.stdout, refused.stdout
assert filters() == before, (before, filters())
print('RECOVERY_REFUSED', foreign, flush=True)

# Remove just the foreign hook; the resulting half-pair must also recover.
sp.run(['tc', 'filter', 'del', 'dev', 'wan0', 'ingress', 'protocol', 'all',
        'pref', '42420', 'handle', '0x10ad', 'bpf'], check=True)
assert pair() == (None, fresh[1])
third = start()
wait_pair(third, (None, fresh[1]))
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
        for prefix in ('RECOVERY_REPLACED ', 'RECOVERY_REFUSED ', 'RECOVERY_CLEAN',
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
