#!/usr/bin/env python3
"""KVM: warm the same LAN A query before, during and after DNS policy import."""
import dns_proxy as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace("import-dns #true", "import-dns #false")
CLIENT = "ip netns exec client python3 /probe.py"
INIT = base.INIT.replace(CLIENT + " client", """
ip netns exec client python3 /probe.py 1
python3 /probe.py enable
python3 /probe.py ready
ip netns exec client python3 /probe.py 2
python3 /probe.py revoke
python3 /probe.py ready
ip netns exec client python3 /probe.py 3
""")

LISTEN, HTTP = base.PEER.split("for expected in")[0].split("with socket.create_server")
PEER = LISTEN + "import threading\n" + (
    "def serve():\n" + "\n".join("    " + line for line in ("with socket.create_server" + HTTP).replace(
        "while feeds:", "while True:"
    ).replace("feeds.pop(request.readline().split()[1])", "feeds[request.readline().split()[1]]").splitlines())
) + r"""
threading.Thread(target=serve, daemon=True).start()
for generation, upstream in enumerate(("10.13.0.200", "192.0.2.54", "10.13.0.200"), 1):
    ready = select.select(listeners, [], [], 10)[0]
    assert [s.getsockname()[0] for s in ready] == [upstream], ready
    query, client = ready[0].recvfrom(4096)
    dns.ZONE, end = dns.decode_name(query, 12)
    assert dns.ZONE == "a.priority.test" and query[end:end+4] == bytes.fromhex("00010001")
    dns.ANSWER_A = f"203.0.113.{generation}"
    print("WIRE", generation, upstream, dns.ZONE, flush=True)
    ready[0].sendto(dns.build_response(query), client)
assert not select.select(listeners, [], [], 1)[0]
print("THREE_UPSTREAM_QUERIES", flush=True)
"""

PROBE = base.PROBE.split("for name, expected in")[0] + r"""
import http.client
from pathlib import Path

phase = sys.argv[1]
if phase in ("enable", "revoke"):
    path = Path("/wan.kdl")
    config = path.read_text()
    old, new = ("false", "true") if phase == "enable" else ("true", "false")
    key = "url \"http://192.0.2.1:8088/policy\"; interval-secs 3600; import-dns #"
    assert key + old in config
    path.write_text(config.replace(key + old, key + new))
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200, response.status
    assert json.loads(response.read())["generation"] == (2 if phase == "enable" else 3)
    conn.close()
    sys.exit(0)

question = dns.encode_name("a.priority.test") + bytes.fromhex("00010001")
for attempt in range(1 if phase == "2" else 2):
    txid = bytes([int(phase), attempt])
    with socket.socket(type=socket.SOCK_DGRAM) as s:
        s.settimeout(4)
        s.connect(("10.14.0.1", 53))
        s.send(dns.header(txid, 0x0100, 1) + question)
        answer = s.recv(4096)
    assert answer[:2] == txid and answer[2] & 128 and not answer[3] & 15, answer
    assert answer[4:8] == bytes.fromhex("00010001") and answer[12:].startswith(question), answer
    address = socket.inet_ntoa(answer[-4:])
    print("LAN_CACHE", phase, attempt, address, flush=True)
    assert address == "203.0.113." + phase, answer
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"THREE_UPSTREAM_QUERIES", "CLEAN_DNS_PROXY", "LOIMI_VM_RESULT=0"}
    if required.difference(lines) or sum(line.startswith("LAN_CACHE ") for line in lines) != 5:
        raise SystemExit("\n".join(lines[-40:]))
    print("\n".join(line for line in lines if line.startswith(("LAN_CACHE ", "WIRE ")) or line in required))
