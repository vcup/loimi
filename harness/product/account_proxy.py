#!/usr/bin/env python3
"""Check subscription admission with an unchanged node and a WAN-side observer."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "feed" { url "http://192.0.2.1:8088/nodes"; interval-secs 1; enforce-account #true; }
    default "group:feed"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
echo ACCOUNT_ADMISSION_OK
"""

PEER = r"""
import json, os, select, socket, threading

def publish():
    headers = {
        "unknown": "",
        "spent": "upload=3; download=7; total=10",
        "refill": "upload=3; download=7; total=20",
        "expired": "upload=3; download=7; total=20; expire=1000000000",
        "renewed": "upload=3; download=7; total=20; expire=4102444800",
    }
    previous = None
    with socket.create_server(("192.0.2.1", 8088)) as server:
        while True:
            conn, addr = server.accept()
            with conn:
                assert addr[0] == "192.0.2.2"
                assert conn.makefile("rb").readline().startswith(b"GET /nodes ")
                # The next fetch proves the previous response has been processed.
                if previous:
                    open("/tmp/received-" + previous, "w").close()
                previous = next(k for k in reversed(headers) if os.path.exists("/tmp/set-" + k) or k == "unknown")
                header = headers[previous]
                extra = "Subscription-Userinfo: " + header + "\r\n" if header else ""
                body = json.dumps([dict(name="same", protocol="http", host="192.0.2.1", port=3128)]).encode()
                conn.sendall(f"HTTP/1.1 200 OK\r\n{extra}Connection: close\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body)

with socket.create_server(("192.0.2.1", 3128)) as proxy, socket.create_server(("10.13.0.200", 9090)) as origin:
    threading.Thread(target=publish, daemon=True).start()
    for expected in (b"unknown", b"refill", b"renewed"):
        ready, _, _ = select.select([proxy, origin], [], [], 15)
        assert ready == [proxy], "unexpected direct connection or missing proxy"
        conn, addr = proxy.accept()
        with conn:
            assert addr[0] == "192.0.2.2"
            conn.settimeout(5)
            reader = conn.makefile("rb")
            assert reader.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
            while True:
                line = reader.readline(4096)
                assert line and len(line) < 4096
                if line == b"\r\n":
                    break
            conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            assert reader.readline() == expected + b"\n"
            conn.sendall(b"ok")
    assert not select.select([proxy, origin], [], [], 0.5)[0]
"""

PROBE = r"""
import os, socket, time
for phase in ["unknown", "spent", "refill", "expired", "renewed"]:
    open("/tmp/set-" + phase, "w").close()
    deadline = time.monotonic() + 10
    while not os.path.exists("/tmp/received-" + phase):
        assert time.monotonic() < deadline, phase
        time.sleep(0.05)
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as sock:
        try:
            sock.sendall(phase.encode() + b"\n")
            reply = sock.makefile("rb").read(2)
        except ConnectionResetError:
            reply = b""
        assert reply == (b"" if phase in ("spent", "expired") else b"ok"), phase
        print("ACCOUNT", phase, flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"ACCOUNT_ADMISSION_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("ACCOUNT_ADMISSION_OK unknown allowed, exhausted blocked, refill allowed, expired blocked, renewed allowed")
