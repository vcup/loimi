#!/usr/bin/env python3
"""KVM: drain three generations of SOCKS5 streams and associations independently."""
import reload_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    default "node:edge"
}
'''

PEER = r"""
import socket, threading
listener = socket.create_server(("192.0.2.1", 1080))
def serve(control, tag):
    with control, socket.socket(type=socket.SOCK_DGRAM) as relay:
        assert control.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050100")
        control.sendall(bytes.fromhex("0500"))
        request = control.recv(10, socket.MSG_WAITALL)
        relay.bind(("192.0.2.1", 0))
        control.sendall(bytes.fromhex("05000001c0000201") + relay.getsockname()[1].to_bytes(2,"big"))
        if request == bytes.fromhex("050100010a0d00c82382"):
            while data := control.recv(1):
                control.sendall(tag + data)
            return
        assert request == bytes.fromhex("05030001000000000000")
        while True:
            packet, peer = relay.recvfrom(512)
            assert packet.startswith(bytes.fromhex("000000010a0d00c82382"))
            if packet[10:] == b"close":
                return
            relay.sendto(packet[:10] + tag + packet[10:], peer)

for i in range(256):
    control, source = listener.accept()
    assert source[0] == "192.0.2.2"
    threading.Thread(target=serve, args=(control, bytes([i])), daemon=True).start()
"""

PROBE = reload_proxy.API + r"""
import time

def check_traffic(actual):
    assert actual["udp_capacity_rejections"] == actual["udp_queue_full_drops"] == 0, actual

def upstream_sockets():
    owned = set()
    for fd in Path(f"/proc/{os.environ['GATEWAY_PID']}/fd").iterdir():
        try:
            owned.add(os.readlink(fd))
        except FileNotFoundError:
            pass
    def count(proto):
        rows = Path("/proc/net/" + proto).read_text().splitlines()[1:]
        return sum(cols[2].startswith("010200C0:") and f"socket:[{cols[9]}]" in owned
                   for cols in map(str.split, rows))
    return count("tcp"), count("udp")

def counts(tcp, udp):
    deadline = time.monotonic() + 4
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
        status = json.loads(conn.getresponse().read())
        conn.close()
        actual = status["tcp_sessions"], status["udp_sessions"]
        upstream = upstream_sockets()
        if actual == (tcp, udp) and upstream == (tcp + udp, udp):
            print("SESSIONS", *actual, flush=True)
            return
        assert time.monotonic() < deadline, (actual, upstream, tcp, udp)
        time.sleep(.02)

def client(kind):
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            sock = socket.socket(type=kind)
            sock.settimeout(3)
            sock.connect(("10.13.0.200", 9090))
            return sock
        finally:
            os.setns(gateway.fileno())

def echo(sock, tag, step):
    data = bytes([step])
    sock.sendall(data)
    assert sock.recv(2, socket.MSG_WAITALL) == bytes([tag]) + data, (tag, step)

base = api("status")[0]
flows = []
for i in range(3):
    if i:
        assert api("reload") == (base + i, False)
    tcp = client(socket.SOCK_STREAM)
    echo(tcp, 2*i, i)
    udp = client(socket.SOCK_DGRAM)
    echo(udp, 2*i+1, i)
    flows.append((tcp, udp))
    counts(i+1, i+1)

for i, (tcp, udp) in enumerate(flows):
    for j in range(i, len(flows)):
        echo(flows[j][0], 2*j, i+3)
        echo(flows[j][1], 2*j+1, i+3)
    tcp.close()
    counts(2-i, 3-i)
    udp.send(b"close")  # Peer closes the SOCKS control channel.
    udp.close()
    counts(2-i, 2-i)
print("RETIRE_FLOW_OK", flush=True)
"""

if __name__ == "__main__":
    init = reload_proxy.INIT.replace("python3 /probe.py", 'GATEWAY_PID="$pid" python3 /probe.py')
    lines = wan.run_vm(CONFIG, init, PEER, PROBE)
    if {"RETIRE_FLOW_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("RETIRE_FLOW_OK")
