#!/usr/bin/env python3
"""KVM: a delayed SOCKS5 reply must not cross an idle UDP expiry."""
import reload_proxy
import udp_reload
import wan_smoke as wan

PEER = r"""
import socket
address = ("192.0.2.1", 1080)
listener = socket.create_server(address)
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind((address[0], 0))
header = bytes.fromhex("000000010a0d00c82382")

def associate(payload):
    control, source = listener.accept()
    assert source[0] == "192.0.2.2"
    with control:
        assert control.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050102")
        control.sendall(bytes.fromhex("0502"))
        assert control.recv(10, socket.MSG_WAITALL) == b"\x01\x04user\x03old"
        control.sendall(bytes.fromhex("0100"))
        assert control.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
        control.sendall(bytes.fromhex("05000001c0000201") + relay.getsockname()[1].to_bytes(2, "big"))
        packet, peer = relay.recvfrom(512)
        assert packet == header + payload, packet
        if payload == b"new":
            relay.sendto(header + b"late-old", old)
            print("LATE_SENT", old, peer, flush=True)
        relay.sendto(packet, peer)
        if payload == b"old":
            assert control.recv(1) == b""
        else:
            packet, source = relay.recvfrom(512)
            assert source == peer and packet == header + b"again"
            relay.sendto(packet, peer)
            control.recv(1)
        return peer

old = associate(b"old")
associate(b"new")
"""

PROBE = reload_proxy.API + r"""
import time

def sessions():
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
    conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
    status = json.loads(conn.getresponse().read())
    conn.close()
    return status["udp_sessions"]

def client():
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            s = socket.socket(type=socket.SOCK_DGRAM)
            s.bind(("0.0.0.0", 40128))
            s.connect(("10.13.0.200", 9090))
            s.settimeout(2)
            return s
        finally:
            os.setns(gateway.fileno())

def echo(s, data):
    s.send(data)
    reply = s.recv(512)
    assert reply == data, reply

with client() as first:
    source = first.getsockname()
    echo(first, b"old")
    assert sessions() == 1
start = time.monotonic()
while sessions():
    assert time.monotonic() - start < 75
    time.sleep(.25)
print("UDP_EXPIRED", source, round(time.monotonic() - start, 2), flush=True)
with client() as second:
    assert second.getsockname() == source
    echo(second, b"new")
    echo(second, b"again")
    try:
        raise AssertionError(second.recv(512))
    except socket.timeout:
        pass
    assert sessions() == 1
print("UDP_LATE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(udp_reload.CONFIG, reload_proxy.INIT, PEER, PROBE, timeout=110)
    evidence = [line for line in lines if line.startswith(("UDP_EXPIRED ", "LATE_SENT "))]
    if len(evidence) != 2 or {"UDP_LATE_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print(*evidence, "UDP_LATE_OK", sep="\n")
