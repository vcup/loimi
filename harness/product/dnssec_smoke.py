#!/usr/bin/env python3
"""Offline KVM DNSSEC smoke. Requires BIND dnssec-keygen and dnssec-signzone."""
import base64
import hashlib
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
unsigned NS ns.unsigned.test.
ns.unsigned A 192.0.2.4
forged NS ns.forged.test.
ns.forged A 192.0.2.5
exact NS ns.exact.test.
ns.exact A 192.0.2.7
optout NS ns.optout.test.
ns.optout A 192.0.2.8
unsupported NS ns.unsupported.test.
ns.unsupported A 192.0.2.9
unsupported DS 12345 253 2 3b4e1fa73976c72ebe505eabbea5395bb628202f7b69d2720dc0d336fdce857d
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
        proofs = {}
        for cut, flags in [("exact", []), ("optout", ["-A"])]:
            subprocess.run(signer + ["-3", "-", "-H", "0", *flags,
                                     "-f", "nsec3", "zone", key], cwd=root, check=True)
            signed = records((root / "nsec3").read_bytes())
            proofs[cut + ".test"] = nsec3_proof(signed, cut, optout=bool(flags))
        return anchor.strip(), zone, proofs


def nsec3_proof(zone, cut, optout):
    apex = b"\x04test\0"
    target = hashlib.sha1(bytes([len(cut)]) + cut.encode() + apex).digest()
    enclosing = hashlib.sha1(apex).digest()
    proof = {}
    for (owner, kind), records in zone.items():
        if kind != 50:
            continue
        start = base64.b32hexdecode(owner[1:33].upper())
        nsec3 = next(rr for rr in records if struct.unpack_from("!H", rr, len(owner))[0] == 50)
        data = nsec3[len(owner) + 10:]
        assert data[0] == 1 and data[2:6] == b"\0\0\0\x14"
        end = data[6:26]
        if start == target:
            assert not optout
            return zone[(apex, 6)] + records
        if optout and (start == enclosing or (data[1] & 1 and
                (start < target < end if start < end else target > start or target < end))):
            proof[owner] = records
    assert optout and 1 <= len(proof) <= 2
    return zone[(apex, 6)] + [rr for rrset in proof.values() for rr in rrset]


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
            apex = dns.encode_name("test")
            cut = next((cut for cut in ("unsigned.test", "forged.test", "unsupported.test", *proofs)
                        if name.lower() == cut or name.lower().endswith("." + cut)), None)
            rcode = 0
            if cut == "unsupported.test" and kind == 43 and name.lower() == cut:
                authority = []
                answers = zone[(owner, kind)]
            elif cut and kind == 43 and name.lower() == cut:
                denial = zone[(owner, 47)] if cut not in proofs else []
                if cut == "forged.test":
                    denial = [rr for rr in denial if struct.unpack_from("!H", rr, len(owner))[0] != 46]
                authority = proofs.get(cut, zone[(apex, 6)] + denial)
                answers = []
            elif cut and kind == 2 and name.lower() == cut:
                authority = []
                nameserver = dns.encode_name("ns." + cut)
                answers = [owner + struct.pack("!HHIH", 2, cls, 600, len(nameserver)) + nameserver]
            elif name.lower() == "missing.unsigned.test" and kind == 1:
                child = dns.encode_name(cut)
                soa = dns.encode_name("ns." + cut) + dns.encode_name("hostmaster." + cut)
                soa += struct.pack("!IIIII", 1, 600, 600, 86400, 600)
                authority = [child + struct.pack("!HHIH", 6, cls, 600, len(soa)) + soa]
                answers = []
                rcode = 3
            elif cut:
                authority = []
                answers = [owner + struct.pack("!HHIH", 1, cls, 600, 4)
                           + socket.inet_aton("192.0.2.6")] if kind == 1 else []
            elif kind == 28:
                authority = zone[(dns.encode_name("test"), 6)] + zone[(owner, 47)]
                answers = []
            else:
                authority = []
                answers = zone.get((owner, kind), [])
            flags = 0x8580 | rcode | (0x20 if cut or name.lower() == "bad.test" else 0)
            reply = struct.pack("!2s5H", query[:2], flags, 1, len(answers), len(authority), 0)
            upstream.sendto(reply + query[12:pos+4] + b"".join(answers + authority), peer)
"""

CLIENT = WIRE + r"""
def check(name, kind, bogus=False, cd=False, insecure=False, nxdomain=False):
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
    assert flags & 0x822f == (0x8002 if bogus else
                             0x8003 if nxdomain else
                             0x8000 if cd or insecure else 0x8020)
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
    if nxdomain:
        assert an == 0 and (False, "unsigned.test", 6) in records
    elif kind == 28:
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
    assert check("host.unsigned.test", 1, insecure=True) == "192.0.2.6"
    check("missing.unsigned.test", 1, insecure=True, nxdomain=True)
    check("host.forged.test", 1, bogus=True)
    check("host.unsupported.test", 1, bogus=True)
    assert check("host.exact.test", 1, insecure=True) == "192.0.2.6"
    assert check("host.optout.test", 1, insecure=True) == "192.0.2.6"
"""


if __name__ == "__main__":
    anchor, zone, proofs = signed_zone()
    wan.CONFIG = wan.CONFIG.replace("[dns]", '[dns]\ndnssec_trust_anchor = "/anchor.key"')
    launch = next(line for line in wan.INIT.splitlines() if "import dns_server" in line)
    wan.INIT = wan.INIT.replace(launch, f"cat >/anchor.key <<'KEY'\n{anchor}\nKEY\n"
                                        "ip netns exec router python3 /peer.py dns &")
    wan.PEER = f"zone = {zone!r}\nproofs = {proofs!r}\n" + SERVER + wan.PEER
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
    print("DNSSEC passed: signed A and AAAA NODATA with AD; authenticated NSEC, NSEC3, and "
          "Opt-Out delegation and unsigned NXDOMAIN without AD; forged delegation, unsupported "
          "DS algorithm, expired signature, and altered A rejected; CD and management verified")
