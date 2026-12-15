#!/usr/bin/env python3
"""KVM: interrupted probe batches must reach every configured node."""
import wan_smoke as wan

PORTS = list(range(3128, 3152))
CONFIG = wan.CONFIG + 'proxy {\n' + ''.join(
    f'    node "n{port}" {{ protocol "http"; host "192.0.2.1"; port {port}; }}\n'
    for port in PORTS
) + '''    probe-http "10.13.0.200:80"
    default "node:n3128"
}
'''

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
while [ ! -S /tmp/ready ]; do sleep 0.05; done
loimi serve --config /wan.kdl --start-lan &
pid=$!
python3 /probe.py
wait "$observer"
kill "$pid"
wait "$pid"
echo CLEAN_FAIRNESS
"""

PEER = f"ports = {PORTS!r}\n" + r"""
import select, socket

listeners = {socket.create_server(("192.0.2.1", p)): p for p in ports}
control = socket.socket(socket.AF_UNIX)
control.bind("/tmp/control")
control.listen()
import os
os.rename("/tmp/control", "/tmp/ready")
channel = control.accept()[0]
channel.settimeout(15)
seen = set()
for batch in range(3):
    # Withhold CONNECT responses until reload cancels all eight probes.
    held = []
    for _ in range(8):
        ready = select.select(listeners, [], [], 55)[0]
        assert ready, (batch, seen)
        server = ready[0]
        sock = server.accept()[0]
        sock.settimeout(5)
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = sock.recv(4096)
            assert chunk
            data += chunk
        assert data.startswith(b"CONNECT 10.13.0.200:80 ")
        held.append(sock)
        seen.add(listeners[server])
    print("PROBE_BATCH", batch, sorted(seen), flush=True)
    assert not select.select(held, [], [], 0)[0]
    if batch < 2:
        channel.sendall(b"R")
        assert channel.recv(1) == b"K"
        for sock in held:
            assert sock.recv(1) == b""
            sock.close()
assert seen == set(ports), sorted(set(ports) - seen)
print("FAIR_PROBES", flush=True)
"""

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + r"""
import http.client, json, socket

channel = socket.socket(socket.AF_UNIX)
channel.connect("/tmp/ready")
channel.settimeout(65)
for _ in range(2):
    assert channel.recv(1) == b"R"
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200, response.status
    assert json.load(response)["running"]
    conn.close()
    channel.sendall(b"K")
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE, timeout=145)
    if not {"FAIR_PROBES", "CLEAN_FAIRNESS", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("FAIR_PROBES 24 nodes across 2 reloads")
