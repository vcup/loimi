#!/usr/bin/env python3
"""Check authenticated DNS over TLS and fail-closed name validation in offline KVM."""
import ssl
import subprocess
import tempfile
from pathlib import Path

import wan_smoke as wan
from dns_smoke import WIRE

CONFIG = wan.CONFIG.replace("10.13.0.200:53", "192.0.2.1:853").replace(
    'dns {', 'dns {\ntls { address "192.0.2.1:853"; server-name "dns.test"; ca-file "/ca.der"; }'
)

INIT = wan.INIT.split("ip -n router addr add 10.13.")[0] + r"""
ip netns exec router python3 /peer.py &
peer=$!
while ! test -f /ready; do kill -0 "$peer"; sleep 0.1; done
for mode in wan wrong; do
    loimi serve --config "/$mode.kdl" --start-lan &
    pid=$!
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    ip netns exec client python3 /probe.py "$mode"
    python3 /probe.py "$mode" management
    kill "$pid"
    wait "$pid"
done
: > /done
wait "$peer"
"""

CLIENT = WIRE + f"TOKEN = {wan.TOKEN!r}\n" + r"""
if len(sys.argv) == 3:
    import http.client, json
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=8)
    conn.request("POST", "/api/v1/dns/resolve", json.dumps({"name":"answer.test", "record_type":"A"}),
                 {"Authorization":"Bearer " + TOKEN, "Content-Type":"application/json"})
    response = conn.getresponse()
    data = json.loads(response.read())
    conn.close()
    print("MANAGEMENT", sys.argv[1], response.status, flush=True)
    if sys.argv[1] == "wan":
        assert response.status == 200 and data["answers"][0]["address"] == "192.0.2.40"
    else:
        assert response.status >= 400 and not data.get("answers")
    sys.exit(0)
question = dns.encode_name("answer.test") + struct.pack("!HH", 1, 1)
with socket.socket(type=socket.SOCK_DGRAM) as client:
    client.settimeout(8)
    client.connect(("10.14.0.1", 53))
    client.send(dns.header(b"DT", 0x0100, 1) + question)
    reply = client.recv(4096)
print("LAN", sys.argv[1], reply, flush=True)
flags, qd, an = struct.unpack_from("!3H", reply, 2)
assert reply[:2] == b"DT" and flags & 0x8200 == 0x8000
if sys.argv[1] == "wan":
    assert flags & 15 == 0 and qd == an == 1
    assert reply[12:12+len(question)] == question
    owner, pos = dns.decode_name(reply, 12 + len(question))
    assert owner == "answer.test" and reply[pos:pos+4] == struct.pack("!HH", 1, 1)
    assert reply[pos+8:pos+14] == b"\x00\x04" + socket.inet_aton("192.0.2.40")
else:
    assert flags & 15 == 2 and an == 0
"""

SERVER = WIRE + r"""
import select
import ssl
from pathlib import Path

config = Path("/wan.kdl").read_text()
assert config.count("dns.test") == 1
Path("/wrong.kdl").write_text(config.replace("dns.test", "wrong.test"))
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("/server.pem", "/server.key")
names = []
context.sni_callback = lambda stream, name, ctx: names.append(name)

def listen(kind, port):
    sock = socket.socket(type=kind)
    sock.bind(("192.0.2.1", port))
    if kind == socket.SOCK_STREAM:
        sock.listen()
    return sock

tls = listen(socket.SOCK_STREAM, 853)
plain = [listen(socket.SOCK_DGRAM, port) for port in (53, 853)]
plain.append(listen(socket.SOCK_STREAM, 53))
Path("/ready").touch()
print("DOT_READY", flush=True)
answered = rejected = 0
while True:
    ready, _, _ = select.select([tls, *plain], [], [], 0.2)
    if not ready:
        if Path("/done").exists():
            break
        continue
    assert ready == [tls], ("plaintext fallback", ready)
    conn, peer = tls.accept()
    with conn:
        assert peer[0] == "192.0.2.2", peer
        conn.settimeout(4)
        assert conn.recv(1, socket.MSG_PEEK) == b"\x16", "non-TLS TCP on 853"
        before = len(names)
        try:
            stream = context.wrap_socket(conn, server_side=True)
        except ssl.SSLError as exc:
            print("TLS rejection", peer, names, exc, flush=True)
            assert answered and set(names[before:]) == {"wrong.test"}
            assert "ALERT" in exc.reason, exc
            rejected += 1
            continue
        with stream, stream.makefile("rb") as reader:
            assert set(names[before:]) == {"dns.test"}, names
            size, = struct.unpack("!H", reader.read(2))
            query = reader.read(size)
            name, offset = dns.decode_name(query, 12)
            assert len(query) == size and name == "answer.test"
            assert query[offset:offset+4] == struct.pack("!HH", 1, 1)
            reply = dns.header(query[:2], 0x8180, 1, 1) + query[12:offset+4]
            reply += struct.pack("!HHHIH", 0xc00c, 1, 1, 60, 4) + socket.inet_aton("192.0.2.40")
            send(stream, reply)
            answered += 1
assert answered == 2 and rejected >= 2, (answered, rejected)
print("DOT_OK", names, "answered", answered, "rejected", rejected, "plaintext 0")
"""


def peer_script():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        def request(*args):
            subprocess.run(["openssl", "req", "-new", "-newkey", "ec", "-pkeyopt",
                            "ec_paramgen_curve:P-256", "-noenc", "-days", "2", *args],
                           cwd=root, check=True, timeout=10)

        request("-x509", "-subj", "/CN=Loimi synthetic CA", "-keyout", "ca.key",
                "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        request("-CA", "ca.pem", "-CAkey", "ca.key", "-subj", "/CN=dns.test",
                "-keyout", "server.key", "-out", "server.pem",
                "-addext", "basicConstraints=critical,CA:FALSE",
                "-addext", "keyUsage=critical,digitalSignature",
                "-addext", "subjectAltName=DNS:dns.test", "-addext", "extendedKeyUsage=serverAuth")
        ca = ssl.PEM_cert_to_DER_cert((root / "ca.pem").read_text())
        files = {"ca.der": ca, "server.pem": (root / "server.pem").read_bytes(),
                 "server.key": (root / "server.key").read_bytes()}
        return "from pathlib import Path\n" + "".join(
            f'Path("/{name}").write_bytes({data!r})\n' for name, data in files.items()
        ) + SERVER


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, peer_script(), CLIENT)
    if "LOIMI_VM_RESULT=0" not in lines or not any(line.startswith("DOT_OK ") for line in lines):
        raise SystemExit("\n".join(lines[-50:]))
    for line in lines:
        if line.startswith(("LAN ", "MANAGEMENT ", "TLS rejection ", "DOT_OK ")):
            print(line)
