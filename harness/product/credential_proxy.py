#!/usr/bin/env python3
"""EG-06: keep a CONNECT tunnel alive across a same-node password change."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "feed" { url "http://192.0.2.1:8088/nodes"; interval-secs 1; }
    default "group:feed"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip -6 addr add 2001:db8:1::1/64 dev lan0 nodad
ip -6 addr add 2001:db8:3::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev edge nodad
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip -n client -6 addr add 2001:db8:1::2/64 dev eth1 nodad
ip -n client -6 route add default via 2001:db8:1::1
ip netns exec client python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
echo CREDENTIAL_ROTATION_OK
"""

PEER_HELPERS = r"""
import base64, json, os, socket, threading

node = "2001:db8:3::1" if ipv6 else "192.0.2.1"
source = "2001:db8:3::2" if ipv6 else "192.0.2.2"
family = socket.AF_INET6 if ipv6 else socket.AF_INET

def request(listener, expected):
    conn, addr = listener.accept()
    assert addr[0] == expected, addr
    conn.settimeout(15)
    header = b""
    while not header.endswith(b"\r\n\r\n"):
        byte = conn.recv(1)
        assert byte and len(header) < 4096
        header += byte
    return conn, header.split(b"\r\n")

def publish():
    previous = None
    with socket.create_server(("192.0.2.1", 8088)) as listener:
        while True:
            conn, lines = request(listener, "192.0.2.2")
            with conn:
                assert lines[0].startswith(b"GET /nodes ")
                # A subsequent fetch starts only after the previous update completed.
                if previous:
                    open("/tmp/served-" + previous, "w").close()
                previous = "new" if os.path.exists("/tmp/rotate") else "old"
                body = json.dumps(entries(previous)).encode()
                if previous == "new":
                    # Exercise a format change without changing the local subscription.
                    bom = bytes.fromhex("efbbbf")
                    encoded = base64.urlsafe_b64encode(bom + body).rstrip(b"=")
                    body = bom + b"\r\n".join(encoded[i:i+32] for i in range(0, len(encoded), 32))
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                             + str(len(body)).encode() + b"\r\n\r\n" + body)

def tunnel(proxy, password, target):
    if protocol == "socks5":
        conn, addr = proxy.accept()
        assert addr[0] == source, addr
        conn.settimeout(15)
        def expect(data):
            assert conn.recv(len(data), socket.MSG_WAITALL) == data
        expect(bytes.fromhex("050102"))
        conn.sendall(bytes.fromhex("0502"))
        expect(b"\x01\x07fixture\x03" + password)
        conn.sendall(bytes.fromhex("0100"))
        import ipaddress
        ip = ipaddress.ip_address(target)
        atyp = 1 if ip.version == 4 else 4
        expect(bytes([5, 1, 0, atyp]) + ip.packed + (9090).to_bytes(2, "big"))
        conn.sendall(bytes.fromhex("05000001000000000000"))
        return conn
    conn, lines = request(proxy, source)
    host = f"[{target}]" if ":" in target else target
    assert lines[0] == f"CONNECT {host}:9090 HTTP/1.1".encode(), lines[0]
    auth = [line for line in lines if line.lower().startswith(b"proxy-authorization:")]
    assert auth == [b"Proxy-Authorization: Basic " + base64.b64encode(b"fixture:" + password)]
    conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
    return conn

"""

PEER = PEER_HELPERS + r"""
def entries(password):
    return [dict(name="same", protocol=protocol, host=node, port=3128,
                 username="fixture", password=password)]

with socket.create_server((node, 3128), family=family) as proxy:
    threading.Thread(target=publish, daemon=True).start()
    with tunnel(proxy, b"old", targets[0]) as old:
        assert old.recv(1) == b"a"
        old.sendall(b"A")
        with tunnel(proxy, b"new", targets[1]) as new:
            assert new.recv(1) == b"b"
            new.sendall(b"B")
            assert old.recv(1) == b"c"
            old.sendall(b"C")
            assert new.recv(1) == b"d"
            new.sendall(b"D")
"""

def probe(targets):
    return f"targets = {targets!r}\n" + r"""
import os, socket, time

def connect(generation):
    deadline = time.monotonic() + 12
    while not os.path.exists("/tmp/served-" + generation):
        assert time.monotonic() < deadline, generation
        time.sleep(0.05)
    return socket.create_connection((targets[int(generation == "new")], 9090), timeout=5)

with connect("old") as old:
    old.sendall(b"a")
    assert old.recv(1) == b"A"
    open("/tmp/rotate", "w").close()
    with connect("new") as new:
        new.sendall(b"b")
        assert new.recv(1) == b"B"
        old.sendall(b"c")
        assert old.recv(1) == b"C"
        new.sendall(b"d")
        assert new.recv(1) == b"D"
"""


if __name__ == "__main__":
    v4, v6 = "10.13.0.200", "2001:db8:2::1"
    for protocol in ("http", "socks5"):
        cases = [(False, (v4, v4)), (False, (v4, v6)), (False, (v6, v4)), (False, (v6, v6)),
                 (True, (v4, v6)), (True, (v6, v4))]
        for ipv6, targets in cases:
            setup = f"targets = {targets!r}\n"
            peer = f"ipv6 = {ipv6!r}\nprotocol = {protocol!r}\n" + setup + PEER
            lines = wan.run_vm(CONFIG, INIT, peer, probe(targets))
            if not {"CREDENTIAL_ROTATION_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
                raise SystemExit("\n".join(lines[-30:]))
            print("CREDENTIAL_ROTATION_OK", protocol, "IPv6" if ipv6 else "IPv4", targets, flush=True)
