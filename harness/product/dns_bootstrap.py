#!/usr/bin/env python3
"""KVM: LAN hosts from one feed must not steer another feed’s node dial."""
import dns_proxy
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "nodes" { url "http://192.0.2.1:8088/nodes"; interval-secs 3600; }
    subscription "policy" { url "http://192.0.2.1:8088/policy"; interval-secs 3600; import-dns #true; }
    default "group:nodes"
}
'''
INIT = dns_proxy.INIT.replace("loimi serve", "echo nameserver 10.14.0.1 >/etc/resolv.conf\nloimi serve")

PEER = r"""
import socket, select
import dns_server as dns

feeds = {
    b"/nodes": b"proxies: [{name: edge, type: http, server: proxy.test, port: 3128}]",
    b"/policy": b'''
proxies: [{name: other, type: http, server: 192.0.2.1, port: 3129}]
dns: {enable: true, use-hosts: true}
hosts: {proxy.test: 192.0.2.54}
''',
}
dns.ZONE = "proxy.test"
dns.ANSWER_A = "192.0.2.53"
upstream = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
upstream.bind(("10.13.0.200", 53))
good, other = [socket.create_server((ip, 3128)) for ip in (dns.ANSWER_A, "192.0.2.54")]
with socket.create_server(("192.0.2.1", 8088)) as http:
    open("/tmp/listening", "w").close()
    while feeds:
        conn, _ = http.accept()
        with conn, conn.makefile("rb") as stream:
            body = feeds.pop(stream.readline().split()[1])
            while stream.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
while True:
    ready, _, _ = select.select([upstream, good, other], [], [], 10)
    assert ready
    if upstream in ready:
        query, addr = upstream.recvfrom(4096)
        assert dns.decode_name(query, 12)[0] == dns.ZONE
        upstream.sendto(dns.build_response(query), addr)
        print("LOCAL_UPSTREAM", flush=True)
        continue
    conn, _ = ready[0].accept()
    with conn, conn.makefile("rb") as stream:
        assert stream.readline().split()[:2] == [b"CONNECT", b"10.13.0.200:9101"]
        while stream.readline() not in (b"", b"\r\n"):
            pass
        print("NODE_CONNECT", conn.getsockname()[0], flush=True)
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        assert stream.read(1) == b"?"
        conn.sendall(b"!")
    break
"""

PROBE = dns_proxy.PROBE.split("for name, expected in")[0] + fake_proxy.PROBE.split("fake = resolve")[0] + r"""
address = resolve("proxy.test")
print("LAN_HOSTS", address, flush=True)
assert address == "192.0.2.54"
with socket.create_connection(("10.13.0.200", 9101), timeout=6) as client:
    client.sendall(b"?")
    assert client.recv(1) == b"!"
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    expected = {"LAN_HOSTS 192.0.2.54", "LOCAL_UPSTREAM", "NODE_CONNECT 192.0.2.53",
                "CLEAN_DNS_PROXY", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
