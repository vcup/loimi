#!/usr/bin/env python3
"""Check active probe cancellation on subscription replacement."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "remote" { url "http://192.0.2.1:8088/feed"; interval-secs 1; }
    probe-http "10.13.0.200:80"
    default "group:remote"
}
'''
INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
wait "$observer"
kill "$pid"
wait "$pid"
echo CLEAN_REVOKE
"""

PEER = r"""
import json, select, socket, time
http = socket.create_server(("192.0.2.1",8088))
proxy = socket.create_server(("192.0.2.1",3128))
held = []
end = time.monotonic() + 42
while time.monotonic() < end:
    ready = select.select([http, proxy], [], [], 4)[0]
    if proxy in ready:
        sock = proxy.accept()[0]
        sock.settimeout(2)
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = sock.recv(4096)
            assert chunk
            data += chunk
        assert data.startswith(b"CONNECT 10.13.0.200:80 ")
        held.append(sock)
        assert len(held) <= 8
    if http in ready:
        revoked = len(held) == 8
        with http.accept()[0] as request:
            assert request.recv(4096).startswith(b"GET /feed ")
            body = json.dumps([dict(name=str(i),protocol="http",host="192.0.2.1",port=3129 if revoked else 3128) for i in range(12)]).encode()
            request.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
        if revoked:
            break
else:
    raise AssertionError("probe round missing")
for sock in held:
    assert sock.recv(1) == b""
    sock.close()
assert not select.select([proxy],[],[],1)[0]
print("PROBES_CANCELLED",flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, "", timeout=80)
    if not {"PROBES_CANCELLED", "CLEAN_REVOKE", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("PROBES_CANCELLED 8 active, 4 queued")
