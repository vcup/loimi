#!/usr/bin/env python3
"""Exercise real UDP collisions, LRU pressure and idle expiry in the WAN VM."""

import subprocess
from types import SimpleNamespace

import wan_smoke as wan


PEER = r"""
import time
import select
listeners = [udp]
for dest in range(9001, 9069):
    extra = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    extra.bind(("10.13.0.200", dest))
    listeners.append(extra)
while True:
    udp = select.select(listeners, [], [], 40)[0][0]
    data, src = udp.recvfrom(128)
    assert src[0] == "192.0.2.2", src
    udp.sendto(data + src[1].to_bytes(2, "big"), src)
    if data == b"idle":
        time.sleep(122)
        udp.sendto(b"expired", src)
    if data == b"done":
        break
"""


CLIENT = r"""
target = address, 9000

def client(ip, number):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(4)
    sock.bind((ip, number))
    sock.connect(target)
    return sock

def receive(sock, data):
    reply = sock.recv(128)
    assert reply[:-2] == data, (reply, data)
    return reply[-2:]

def mapping(sock, translated):
    ip, number = sock.getsockname()
    key = inet_aton(ip) + inet_aton(address) + struct.pack("!HH", number, 9000) + struct.pack("=I", 17)
    assert bpf.bpf_map_lookup_elem(maps[b"forward"], key, port) == 0
    assert port.raw == translated
    wire = inet_aton(peer) + key[4:8] + translated + key[10:]
    assert bpf.bpf_map_lookup_elem(maps[b"reverse"], wire, binding) == 0
    assert binding.raw[:16] == key

a = client("10.14.0.100", 55000)
b = client("10.14.0.201", 55000)
def collision():
    a.send(b"first")
    b.send(b"second")
    x = receive(a, b"first")
    y = receive(b, b"second")
    assert x != y
    mapping(a, x)
    mapping(b, y)
    print("LOAD_PORTS", int.from_bytes(x, "big"), int.from_bytes(y, "big"), flush=True)

collision()
# Split across remote ports to avoid saturating one NAT port space.
for dest in range(9001, 9069):
    for number in range(10000, 11000):
        with client("10.14.0.201", number) as sock:
            sock.connect((address, dest))
            data = struct.pack("!HH", number, dest)
            sock.send(data)
            try:
                receive(sock, data)
            except socket.timeout:
                raise AssertionError((number, dest))
print("LOAD_ECHO 68000", flush=True)
collision()
a.send(b"idle")
mapping(a, receive(a, b"idle"))
a.settimeout(125)
try:
    stale = a.recv(128)
except socket.timeout:
    pass
else:
    raise AssertionError(stale)
a.settimeout(4)
a.send(b"done")
mapping(a, receive(a, b"done"))
print("LOAD_EXPIRY_OK")
"""


def run(command, **kwargs):
    if command[0] != "qemu-system-x86_64":
        return subprocess.run(command, **kwargs)
    kwargs["timeout"] = 240
    result = subprocess.run(command, **kwargs)
    for line in result.stdout.splitlines():
        if line.startswith("LOAD_"):
            print(line)
    if "LOAD_EXPIRY_OK" not in result.stdout.splitlines():
        raise SystemExit("\n".join(result.stdout.splitlines()[-40:]))
    return result


if __name__ == "__main__":
    wan.subprocess = SimpleNamespace(run=run, check_output=subprocess.check_output,
                                     DEVNULL=subprocess.DEVNULL, PIPE=subprocess.PIPE)
    wan.INIT = wan.INIT.replace("ip netns exec client python3 /probe.py\n",
                                "ip -n client addr add 10.14.0.201/24 dev eth1\n"
                                "ip netns exec client python3 /probe.py\n")
    wan.PEER += PEER
    wan.PROBE += CLIENT
    wan.main()
