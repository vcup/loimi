#!/usr/bin/env python3
"""KVM: root NS question and answer identity drive DNS fallback."""
import probe_http_status as http
import wan_smoke as wan

PEER = r"""
import socket, select, ipaddress
from pathlib import Path
listeners = {socket.create_server(("192.0.2.1", 3120+i)): i for i in range(8)}
relay = socket.socket(type=socket.SOCK_DGRAM)
relay.bind(("192.0.2.1", 3128))
relay.settimeout(4)
Path("/tmp/ready").touch()
seen = set()
held = []
for n in range(15):
    ready = select.select(list(listeners), [], [], 10)[0]
    assert ready, (n, seen)
    server = ready[0]
    index = listeners[server]
    print("DNS_ASSOC", n, index, flush=True)
    conn, peer = server.accept()
    assert peer[0] == "192.0.2.2"
    # Closing a live control stream would add an unrelated passive failure.
    if n >= 8:
        held.append(conn)
    conn.settimeout(4)
    assert conn.recv(3, socket.MSG_WAITALL) == bytes.fromhex("050100")
    conn.sendall(bytes.fromhex("0500"))
    assert conn.recv(10, socket.MSG_WAITALL) == bytes.fromhex("05030001000000000000")
    conn.sendall(bytes.fromhex("05000001c00002010c38"))
    packet, src = relay.recvfrom(1024)
    target = ipaddress.ip_address(host.strip("[]"))
    if n >= 8:
        target += 1
    address = bytes([0,0,0,4 if target.version == 6 else 1]) + target.packed + bytes.fromhex("0035")
    assert packet.startswith(address) and src[0] == "192.0.2.2"
    data = packet[len(address):]
    if n < 8:
        assert index not in seen
        seen.add(index)
        question = bytes.fromhex("0000020001")
        assert data[12:17] == question
        txid = data[:2]
        flags = bytes.fromhex("8180")
        owner = b"\0"
        ns = bytes.fromhex("026e7300")
        if index == 1: ns = b"\x05other\0"  # content is not authenticated
        if index == 2: txid = bytes([txid[0]^1,txid[1]])
        if index == 3: question = bytes.fromhex("0000010001")
        if index == 4: owner = b"\x03alt\0"
        if index == 5: flags = bytes.fromhex("8380")
        rr_class = 3 if index == 6 else 1
        kind = 1 if index == 7 else 2
        rr = owner + bytes([0,kind,0,rr_class,0,0,0,60,0,len(ns)]) + ns
        response = txid + flags + bytes.fromhex("0001000100000000") + question + rr
    else:
        assert data == bytes([n-7])
        assert index == (1 if n == 8 else 0), (n, index)
        response = bytes([index])
    relay.sendto(address + response, src)
    if n < 8:
        assert conn.recv(1) == b""
        conn.close()
    else:
        assert relay.recvfrom(1024)[0] == address + b"done"
assert not select.select(list(listeners), [], [], .2)[0]
print("DNS_ROUTE_OK", flush=True)
"""

PROBE = http.STATUS + r"""
samples = view["probe_success"], view["probe_failure"]
assert samples == (2, 6), samples
assert not view["recent_decisions"]
with open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
import ipaddress
clients = []
for i in range(1, 8):
    conn = socket.socket(socket.AF_INET6 if ":" in host else socket.AF_INET, socket.SOCK_DGRAM)
    clients.append(conn)
    conn.settimeout(4)
    if ":" in host:
        conn.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_TCLASS, i << 2)
    else:
        conn.setsockopt(socket.IPPROTO_IP, socket.IP_TOS, i << 2)
    conn.connect((str(ipaddress.ip_address(host.strip("[]")) + 1), 53))
    conn.send(bytes([i]))
    assert conn.recv(1) == bytes([1 if i == 1 else 0])
    conn.send(b"done")
print("DNS_CHECK_OK", flush=True)
"""

if __name__ == "__main__":
    for host in ("10.13.0.200", "[2001:db8:2::1]"):
        config = http.config(host).replace("probe-http", "probe-dns").replace(":80", ":53").replace('protocol "http"', 'protocol "socks5"')
        for i in range(1, 8):
            config = config.replace(f'port "{9000+i}"', f'network "udp"; dscp {i}')
        setup = f"host = {host!r}\n"
        lines = wan.run_vm(config, http.INIT, setup + PEER, setup + PROBE)
        if not {"DNS_ROUTE_OK", "DNS_CHECK_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-30:]))
        print("DNS_PROBE_STATUS_OK", host, flush=True)
