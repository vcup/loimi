#!/usr/bin/env python3
"""Prove DNSSEC validation traffic uses the configured DoT peer in offline KVM."""
import dns_tls as dot
import dnssec_smoke as sec
import wan_smoke as wan


INIT = dot.INIT.split("for mode in")[0] + r"""
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip netns exec client python3 /probe.py
kill "$pid"
wait "$pid"
: > /done
wait "$peer"
"""

# Reuse the signed fixture’s response logic inside the authenticated stream.
def peer_script(anchor, zone, proofs):
    setup = dot.peer_script().removesuffix(dot.SERVER)
    setup += f'Path("/anchor.key").write_text({anchor!r})\nzone = {zone!r}\nproofs = {proofs!r}\n'
    server = dot.SERVER[:dot.SERVER.index("            name, offset =")]
    server = server.replace("answered = rejected = 0", "from collections import Counter\nseen = set()\ncounts = Counter()")
    server = server[:server.index("        try:")] + "        stream = context.wrap_socket(conn, server_side=True)\n" + server[server.index("        with stream,"):]
    response = sec.SERVER[sec.SERVER.index("            name, pos ="):sec.SERVER.index("            upstream.sendto")]
    return setup + server + "            assert len(query) == size\n" + response + r"""
            assert cls == 1
            counts[kind] += 1
            seen.add((name.lower(), kind))
            send(stream, reply + query[12:pos+4] + b"".join(answers + authority))
required = {("loimi.test", 1), ("test", 48), ("host.unsigned.test", 1),
            ("unsigned.test", 2), ("unsigned.test", 43), ("ns.test", 28)}
assert required <= seen, required - seen
print("DOT_PROOF_OK", "dns.test", "queries", sum(counts.values()), dict(counts), "plaintext 0")
"""


if __name__ == "__main__":
    config = dot.CONFIG.replace("dns {", 'dns {\ndnssec-trust-anchor "/anchor.key"')
    lines = wan.run_vm(config, INIT, peer_script(*sec.signed_zone()), sec.CLIENT)
    if "LOIMI_VM_RESULT=0" not in lines or not any(line.startswith("DOT_PROOF_OK ") for line in lines):
        raise SystemExit("\n".join(lines[-60:]))
    for line in lines:
        if line.startswith(("DNSSEC ", "DOT_PROOF_OK ")):
            print(line)