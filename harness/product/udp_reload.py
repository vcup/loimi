#!/usr/bin/env python3
"""KVM: distinguish surviving UDP associations from new flows across reloads."""
import reload_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "socks5"; host "192.0.2.1"; port 1080; username "user"; password "old"; }
    default "node:edge"
}
'''

PEER = r"""
import socket, threading
address = ("192.0.2.1", 1080)
listener = socket.create_server(address)
shared = socket.socket(type=socket.SOCK_DGRAM)
shared.bind((address[0], 0))
old_peer = []
def serve(control, tag):
    with control:
        relay = shared if tag in (bytes([0]), bytes([3]), bytes([4])) else socket.socket(type=socket.SOCK_DGRAM)
        if relay is not shared:
            relay.bind((address[0], 0))
        assert control.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050102")
        control.sendall(bytes.fromhex("0502"))
        password = b"old" if tag[0] < 2 else b"new"
        assert control.recv(10, socket.MSG_WAITALL) == b"\x01\x04user\x03" + password
        control.sendall(bytes.fromhex("0100"))
        assert control.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
        control.sendall(bytes.fromhex("05000001c0000201") + relay.getsockname()[1].to_bytes(2,"big"))
        if tag == bytes([3]):
            import select
            ready, _, _ = select.select([control, relay], [], [], 3)
            if ready == [control] and not control.recv(1):
                print("REUSE_REFUSED", flush=True)
                return
            raise AssertionError("retired UDP port was reused")
        while True:
            packet, peer = relay.recvfrom(512)
            assert packet.startswith(bytes.fromhex("000000010a0d00c82382"))
            if packet[10:] == b"close":
                old_peer.append(peer)
                control.shutdown(socket.SHUT_RDWR)
                return
            if packet[10:] == b"reopened":
                assert relay is shared and old_peer
                print("RELAY_PORTS", relay.getsockname()[1], old_peer[0][1], peer[1], flush=True)
                relay.sendto(packet[:10] + b"late", old_peer[0])
            relay.sendto(packet[:10] + tag + packet[10:], peer)
for i in range(256):
    control, source = listener.accept()
    assert source[0] == "192.0.2.2"
    threading.Thread(target=serve, args=(control, bytes([i])), daemon=True).start()
"""

PROBE = reload_proxy.API + r"""
def check_traffic(actual):
    assert actual["udp_capacity_rejections"] == 0, actual
    assert actual["udp_queue_full_drops"] == 0, actual

def client():
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            s = socket.socket(type=socket.SOCK_DGRAM)
            s.connect(("10.13.0.200", 9090))
            s.settimeout(1)
            return s
        finally:
            os.setns(gateway.fileno())

def echo(sock, tag, data):
    sock.send(data)
    assert sock.recv(512) == bytes([tag]) + data

def denied(sock):
    sock.send(b"deny")
    try:
        raise AssertionError(sock.recv(512))
    except socket.timeout:
        pass

config = Path("/wan.kdl")
original = config.read_text()
with client() as held, client() as second, client() as third:
    ports = Path("/proc/sys/net/ipv4/ip_local_port_range")
    original_ports = ports.read_text()
    with socket.socket(type=socket.SOCK_DGRAM) as reserved:
        reserved.bind(("0.0.0.0", 45001))
        ports.write_text("45000 45001\n")
        try:
            echo(held, 0, b"first")
        finally:
            ports.write_text(original_ports)
    assert api("pause")[1]
    denied(second)
    echo(held, 0, b"paused")
    assert not api("resume")[1]
    echo(second, 1, b"resumed")
    before = api("status")[0]
    config.write_text(original.replace('default "node:edge"', 'default "reject"'))
    assert api("reload") == (before + 1, False)
    denied(third)
    echo(held, 0, b"old")
    echo(second, 1, b"second")
    config.write_text(original.replace('password "old"', 'password "new"'))
    assert api("reload") == (before + 2, False)
    echo(third, 2, b"restored")
    echo(held, 0, b"survived")
    import time
    source = held.getsockname()
    held.send(b"close")
    deadline = time.monotonic() + 3
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
        status = json.loads(conn.getresponse().read())
        conn.close()
        if status["udp_sessions"] == 2:
            break
        assert time.monotonic() < deadline, status["udp_sessions"]
        time.sleep(.02)
    with socket.socket(type=socket.SOCK_DGRAM) as reserved:
        reserved.bind(("0.0.0.0", 45001))
        ports.write_text("45000 45001\n")
        try:
            denied(held)
        finally:
            ports.write_text(original_ports)
    assert held.getsockname() == source
    echo(held, 4, b"reopened")
    echo(held, 4, b"new only")
    try:
        raise AssertionError(held.recv(512))
    except socket.timeout:
        pass
    print("UDP_GENERATIONS_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, reload_proxy.INIT, PEER, PROBE)
    if {"REUSE_REFUSED", "UDP_GENERATIONS_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    ports, = [line for line in lines if line.startswith("RELAY_PORTS ")]
    print(ports)
    print("UDP_GENERATIONS_OK")
