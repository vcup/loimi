#!/usr/bin/env python3
"""Two HTTP CONNECT hops, isolated credentials and no fallback on 407."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "first" { protocol "http"; host "192.0.2.1"; port 3128; username "one"; password "first-key"; }
    node "last" { protocol "http"; host "192.0.2.1"; port 3129; username "two"; password "last-key"; }
    chain "path" { hop "first"; hop "last"; }
    default "node:path"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
for hop in 0 2 1; do
    ip netns exec client python3 /probe.py client "$hop"
    python3 /probe.py status "$hop"
done
echo CHAIN_STATUS_OK
wait "$observer"
kill "$pid"
wait "$pid"
echo CHAIN_PROXY_OK
"""

PEER = r"""
import base64, select, socket

socket.setdefaulttimeout(8)
edge = "192.0.2.1"
origin = ("10.13.0.200", 9090)
ok = b"HTTP/1.1 200 OK\r\n\r\n"
denied = b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"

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

def expect_closed(conn):
    try:
        assert not conn.recv(1)
    except ConnectionResetError:
        pass

first = socket.create_server((edge, 3128))
last = socket.create_server((edge, 3129))
target = socket.create_server(origin)
for failure in (None, "last", "first"):
    incoming, peer = first.accept()
    assert peer[0] == "192.0.2.2"
    with incoming:
        verify(incoming, b"192.0.2.1:3129", b"one:first-key")
        if failure == "first":
            incoming.sendall(denied)
            expect_closed(incoming)
            continue
        with socket.create_connection(last.getsockname()) as forward, last.accept()[0] as second:
            assert second.getpeername() == forward.getsockname()
            incoming.sendall(ok)
            forward.sendall(header(incoming))
            verify(second, b"10.13.0.200:9090", b"two:last-key")
            second.sendall(denied if failure else ok)
            incoming.sendall(header(forward))
            if failure:
                expect_closed(incoming)
                continue
            with socket.create_connection(origin) as out, target.accept()[0] as endpoint:
                assert endpoint.getpeername() == out.getsockname()
                forward.sendall(incoming.recv(1))
                out.sendall(second.recv(1))
                assert endpoint.recv(1) == b"q"
                # Propagate a clean FIN through both hops before replying.
                assert incoming.recv(1) == b""
                forward.shutdown(socket.SHUT_WR)
                assert second.recv(1) == b""
                out.shutdown(socket.SHUT_WR)
                assert endpoint.recv(1) == b""
                endpoint.sendall(b"r")
                second.sendall(out.recv(1))
                incoming.sendall(forward.recv(1))
# Any bypass, direct retry or replay would leave a connection queued.
assert not select.select([first, last, target], [], [], 0.5)[0]
print("CHAIN_AUTH_NO_LEAK", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import base64, json, socket, sys

hop = int(sys.argv[2])
if sys.argv[1] == "status":
    path = "/api/v1/proxy/status"
    get(path, 401)
    _, raw = get(path, 200, True)
    for pair in (b"one:first-key", b"two:last-key"):
        assert pair.split(b":")[1] not in raw and base64.b64encode(pair) not in raw
    assert TOKEN.encode() not in raw
    expected = {"hop": hop, "stage": "handshake"} if hop else None
    assert json.loads(raw)["last_chain_failure"] == expected, hop
else:
    success = hop == 0
    with socket.create_connection(("10.13.0.200", 9090), timeout=6) as conn:
        try:
            conn.sendall(b"q")
            if success:
                conn.shutdown(socket.SHUT_WR)
            assert conn.recv(1) == (b"r" if success else b"")
            if success:
                assert conn.recv(1) == b""
                print("CHAIN_HALF_CLOSE_OK", flush=True)
        except ConnectionResetError:
            assert not success
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"CHAIN_AUTH_NO_LEAK", "CHAIN_STATUS_OK", "CHAIN_PROXY_OK",
                "CHAIN_HALF_CLOSE_OK", "LOIMI_VM_RESULT=0"}
    if not required.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("CHAIN_PROXY_OK two CONNECT hops, half-close, separate auth, 407 fails closed, authenticated hop diagnostics")
