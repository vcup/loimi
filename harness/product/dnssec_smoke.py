#!/usr/bin/env python3
"""Offline KVM DNSSEC smoke. Requires BIND dnssec-keygen and dnssec-signzone."""
import struct
import subprocess
import tempfile
from pathlib import Path

import wan_smoke as wan
from dns_smoke import WIRE


def signed_zone():
    with tempfile.TemporaryDirectory(dir=wan.ROOT / "target") as tmp:
        root = Path(tmp)
        key = subprocess.check_output([
            "dnssec-keygen", "-q", "-a", "ECDSAP256SHA256", "-f", "KSK", "test.",
        ], cwd=root, text=True).strip()
        anchor = (root / (key + ".key")).read_text()
        (root / "zone").write_text("""$TTL 600
@ IN SOA ns.test. hostmaster.test. 1 600 600 86400 600
@ NS ns.test.
ns A 192.0.2.1
bad A 192.0.2.1
expired A 192.0.2.3
loimi A 10.13.0.200
""" + anchor)
        signer = [
            "dnssec-signzone", "-n", "1", "-z", "-o", "test.", "-O", "raw",
        ]
        subprocess.run(signer + ["-f", "signed", "zone", key], cwd=root, check=True)
        zone = records((root / "signed").read_bytes())
        # Skip post-sign verification only for the deliberately past validity window.
        subprocess.run(signer + ["-P", "-s", "20200101000000", "-e", "20200102000000",
                                 "-f", "past", "zone", key], cwd=root, check=True)
        expired = (b"\x07expired\x04test\0", 1)
        zone[expired] = records((root / "past").read_bytes())[expired]
        return anchor.strip(), zone


def records(raw):
    # BIND raw v1 has a 24-byte header and one length-prefixed block per RRset.
    assert struct.unpack_from("!II", raw) == (2, 1)
    raw = raw[24:]
    result = {}
    while raw:
        length, cls, kind, covered, ttl, count, size = struct.unpack_from("!IHHHIIH", raw)
        assert count == 1 and 20 + size < length <= len(raw)
        owner = raw[20:20 + size]
        data = raw[20 + size:length]
        if owner == b"\x03bad\x04test\0" and kind == 1:
            assert data == bytes.fromhex("0004c0000201")
            data = bytes.fromhex("0004c0000202")  # Keep signature over .1.
        rr = owner + struct.pack("!HHI", kind, cls, ttl) + data
        result.setdefault((owner, covered or kind), []).append(rr)
        raw = raw[length:]
    return result


SERVER = WIRE + r"""
if sys.argv[1:] == ["dns"]:
    with socket.socket(type=socket.SOCK_DGRAM) as upstream:
        upstream.bind(("10.13.0.200", 53))
        while True:
            query, peer = upstream.recvfrom(4096)
            name, pos = dns.decode_name(query, 12)
            kind, cls = struct.unpack_from("!HH", query, pos)
            owner = dns.encode_name(name.lower())
            print("DNSSEC upstream", name, kind, flush=True)
            if kind == 28:
                authority = zone[(dns.encode_name("test"), 6)] + zone[(owner, 47)]
                answers = []
            else:
                authority = []
                answers = zone[(owner, kind)]
            flags = 0x8580 | (0x20 if name.lower() == "bad.test" else 0)
            reply = struct.pack("!2s5H", query[:2], flags, 1, len(answers), len(authority), 0)
            upstream.sendto(reply + query[12:pos+4] + b"".join(answers + authority), peer)
"""

CLIENT = WIRE + r"""
def check(name, kind, bogus=False, cd=False):
    question = dns.encode_name(name) + struct.pack("!HH", kind, 1)
    packet = dns.header(b"DS", 0x0110 if cd else 0x0100, 1, arcount=1) + question
    packet += struct.pack("!BHHIH", 0, 41, 1232, 0x8000, 0)
    with socket.socket(type=socket.SOCK_DGRAM) as client:
        client.settimeout(5)
        client.connect(("10.14.0.1", 53))
        client.send(packet)
        reply = client.recv(4096)
    txid, flags, qd, an, ns, ar = struct.unpack_from("!2s5H", reply)
    print("DNSSEC LAN", name, kind, hex(flags), an, ns, flush=True)
    assert txid == b"DS" and qd == 1 and reply[12:12+len(question)] == question
    assert flags & 0x822f == (0x8000 if cd else 0x8002 if bogus else 0x8020)
    if bogus:
        assert an == 0
        return
    pos = 12 + len(question)
    records = {}
    for index in range(an + ns):
        owner, pos = dns.decode_name(reply, pos)
        rrtype, cls, ttl, size = struct.unpack_from("!HHIH", reply, pos)
        records[index < an, owner, rrtype] = reply[pos+10:pos+10+size]
        pos += 10 + size
    if kind == 28:
        assert an == 0 and (False, name, 47) in records and (False, "test", 6) in records
    else:
        return socket.inet_ntoa(records[True, name, 1])

address = check("loimi.test", 1)
assert address == "10.13.0.200"
if len(sys.argv) == 1:
    check("expired.test", 1, bogus=True)
    assert check("bad.test", 1, cd=True) == "192.0.2.2"
    check("bad.test", 1, bogus=True)
    check("ns.test", 28)
"""


if __name__ == "__main__":
    anchor, zone = signed_zone()
    wan.CONFIG = wan.CONFIG.replace("[dns]", '[dns]\ndnssec_trust_anchor = "/anchor.key"')
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, f"cat >/anchor.key <<'KEY'\n{anchor}\nKEY\n"
                                        "ip netns exec router python3 /peer.py dns &")
    wan.PEER = f"zone = {zone!r}\n" + SERVER + wan.PEER
    start = wan.PROBE.index("with socket.socket")
    end = wan.PROBE.index("if sys.argv", start)
    wan.PROBE = wan.PROBE[:start] + CLIENT + wan.PROBE[end:]
    wan.MANAGEMENT += r"""
for name in ("ns.test", "bad.test"):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/dns/resolve", json.dumps({"name": name, "record_type": "A"}),
                 {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
    response = conn.getresponse()
    body = json.load(response)
    conn.close()
    if name == "ns.test":
        assert response.status == 200 and [a["address"] for a in body["answers"]] == ["192.0.2.1"], body
    else:
        assert 500 <= response.status < 600 and body["outcome"] == "dnssec" and not body.get("answers"), (response.status, body)
"""
    wan.main()
    print("DNSSEC passed: signed A and AAAA NODATA with AD, expired and altered A rejected, CD answer isolated with AD clear, management good/bogus verified")
