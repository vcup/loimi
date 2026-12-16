#!/usr/bin/env python3
"""A delayed positive answer must not trigger retry after DNS authorization changes."""
import dns_revoke_retry as fixture
import wan_smoke as wan

CONFIG = fixture.base.CONFIG.replace('dns {', 'dns {\n    response { cidr "192.0.2.0/24"; action "retry"; }', 1)
PEER = fixture.PEER.replace("dns.header(packet[:2], 0x8182, 1) + packet[12:]",
                           "dns.build_response(packet)").replace("first.sendto(",
                           'dns.ZONE = "origin.test"\ndns.ANSWER_A = "192.0.2.10"\nfirst.sendto(')

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, fixture.INIT, PEER, fixture.PROBE)
    required = {"OLD_VIEW_SERVFAIL", "NO_REVOKED_RETRY", "CLEAN_DNS_PROXY", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("POSITIVE_NO_REVOKED_RETRY")
