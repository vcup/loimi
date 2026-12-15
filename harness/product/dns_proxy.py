#!/usr/bin/env python3
"""KVM: subscription DNS defaults, cross-feed priorities and local allowlist."""
import wan_smoke as wan


CONFIG = wan.CONFIG.replace('dns-upstream "10.13.0.200:53"', '''dns-upstream "10.13.0.200:53"
dns-upstream "192.0.2.53:53"
dns-upstream "192.0.2.54:53"''') + """proxy {
    subscription "defaults" { url "http://192.0.2.1:8088/defaults"; interval-secs 3600; import-dns #true; }
    subscription "policy" { url "http://192.0.2.1:8088/policy"; interval-secs 3600; import-dns #true; }
    default "reject"
}
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
for ipaddr in 53 54 55; do ip -n router addr add 192.0.2.$ipaddr/32 dev edge; done
ip netns exec router python3 /peer.py &
observer=$!
python3 -c 'import os,time; end=time.monotonic()+4
while not os.path.exists("/tmp/listening"):
    assert time.monotonic()<end
    time.sleep(.05)'
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py ready
ip netns exec client python3 /probe.py client
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo CLEAN_DNS_PROXY
"""

PEER = r"""
import socket, select
import dns_server as dns

base = b'''proxies:
  - {name: relay, type: http, server: 192.0.2.1, port: 3128}
dns:
  enable: true
'''
feeds = {
    b"/defaults": b"  nameserver: [192.0.2.55, 192.0.2.53]\n",
    b"/policy": b'''  nameserver-policy:
    "+.priority.test": 192.0.2.54
    blocked.test: 192.0.2.55
''',
}
listeners = [socket.create_server(("192.0.2.55", 53))]
for ip in ("10.13.0.200", "192.0.2.53", "192.0.2.54", "192.0.2.55"):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((ip, 53))
    listeners.append(sock)
with socket.create_server(("192.0.2.1", 8088)) as http:
    http.settimeout(10)
    open("/tmp/listening", "w").close()
    while feeds:
        conn, addr = http.accept()
        with conn:
            request = conn.makefile("rb")
            body = base + feeds.pop(request.readline().split()[1])
            while request.readline() not in (b"", b"\r\n"):
                pass
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                         + str(len(body)).encode() + b"\r\n\r\n" + body)
for expected in ("192.0.2.53", "192.0.2.54"):
    ready = select.select(listeners, [], [], 10)[0]
    assert [s.getsockname()[0] for s in ready] == [expected], ready
    q, client = ready[0].recvfrom(4096)
    dns.ZONE, _ = dns.decode_name(q, 12)
    dns.ANSWER_A = expected
    ready[0].sendto(dns.build_response(q), client)
assert not select.select(listeners, [], [], .5)[0]
print("NO_UNAUTHORIZED_DNS", flush=True)
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys, time
import dns_server as dns

if sys.argv[1] == "ready":
    for _ in range(80):
        _, body = get("/api/v1/proxy/status", 200, True)
        feeds = json.loads(body)["subscriptions"]
        if len(feeds) == 2 and all(f["state"] == "ready" for f in feeds):
            sys.exit(0)
        time.sleep(.1)
    raise RuntimeError("subscriptions unavailable")

for name, expected in [("default.test", "192.0.2.53"), ("a.priority.test", "192.0.2.54"),
                       ("blocked.test", None)]:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.settimeout(5)
        s.connect(("10.14.0.1", 53))
        s.send(dns.header(b"ab", 0x0100, 1) + dns.encode_name(name) + bytes.fromhex("00010001"))
        answer = s.recv(4096)
        if expected is None:
            assert answer[:2] == b"ab" and answer[3] & 15 == 2 and answer[6:8] == bytes(2), answer
            print("LAN_DNS", name, "SERVFAIL", flush=True)
            continue
        assert answer[:2] == b"ab" and answer[3] & 15 == 0 and answer[6:8] == b"\x00\x01"
        assert socket.inet_ntoa(answer[-4:]) == expected, answer
        print("LAN_DNS", name, expected, flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"NO_UNAUTHORIZED_DNS", "CLEAN_DNS_PROXY", "LOIMI_VM_RESULT=0"}
    if required.difference(lines) or sum(l.startswith("LAN_DNS ") for l in lines) != 3:
        raise SystemExit("\n".join(lines[-30:]))
    print("\n".join(l for l in lines if l.startswith("LAN_DNS ") or l in required))
