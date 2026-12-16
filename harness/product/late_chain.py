#!/usr/bin/env python3
"""KVM: a delayed origin reply survives FIN across two HTTP CONNECT hops."""
from chain_proxy import CONFIG
from late_stream import INIT
import wan_smoke as wan

PEER = r"""
import base64, select, socket, time

socket.setdefaulttimeout(6)
first = socket.create_server(("192.0.2.1", 3128))
last = socket.create_server(("192.0.2.1", 3129))
target = socket.create_server(("10.13.0.200", 9090))
ok = b"HTTP/1.1 200 OK\r\n\r\n"

def header(conn):
    data = b""
    while not data.endswith(b"\r\n\r\n"):
        byte = conn.recv(1)
        assert byte and len(data) < 4096
        data += byte
    return data

def verify(conn, target, pair):
    lines = header(conn).split(b"\r\n")
    assert lines[0] == b"CONNECT " + target + b" HTTP/1.1"
    auth = [line for line in lines if line.lower().startswith(b"proxy-authorization:")]
    assert auth == [b"Proxy-Authorization: Basic " + base64.b64encode(pair)]

def relay(source, dest):
    with source.makefile("rb") as stream:
        dest.sendall(stream.read())
    dest.shutdown(socket.SHUT_WR)

with first.accept()[0] as incoming, socket.create_connection(last.getsockname()) as forward, \
     last.accept()[0] as second, socket.create_connection(target.getsockname()) as out, \
     target.accept()[0] as endpoint:
    assert incoming.getpeername()[0] == "192.0.2.2"
    assert second.getpeername() == forward.getsockname()
    assert endpoint.getpeername() == out.getsockname()
    verify(incoming, b"192.0.2.1:3129", b"one:first-key")
    incoming.sendall(ok)
    forward.sendall(header(incoming))
    verify(second, b"10.13.0.200:9090", b"two:last-key")
    second.sendall(ok)
    incoming.sendall(header(forward))
    relay(incoming, forward)
    relay(second, out)
    with endpoint.makefile("rb") as stream:
        assert stream.read() == b"chain"
    print("CHAIN_ORIGIN_EOF", flush=True)
    time.sleep(.25)
    endpoint.sendall(b"late:chain")
    endpoint.shutdown(socket.SHUT_WR)
    relay(out, second)
    relay(forward, incoming)
assert not select.select([first, last, target], [], [], .5)[0]
print("CHAIN_PATH_OK", flush=True)
"""

PROBE = r"""
import socket
with socket.create_connection(("10.13.0.200", 9090), timeout=6) as conn:
    conn.sendall(b"chain")
    conn.shutdown(socket.SHUT_WR)
    with conn.makefile("rb") as stream:
        assert stream.read() == b"late:chain"
print("CHAIN_LAN_LATE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = ["CHAIN_ORIGIN_EOF", "CHAIN_LAN_LATE_OK"]
    if ([line for line in lines if line in expected] != expected
            or "CHAIN_PATH_OK" not in lines or "LOIMI_VM_RESULT=0" not in lines):
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, "CHAIN_PATH_OK", sep="\n")
