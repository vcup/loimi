#!/usr/bin/env python3
"""DNS health timeout must not extend an otherwise idle UDP association."""
import late_dns
import wan_smoke as wan

PEER = late_dns.PEER.split("relay.sendto")[0] + r"""
start = time.monotonic()
control.settimeout(87)
assert control.recv(1) == b""
elapsed = time.monotonic() - start
print("IDLE_SECONDS", elapsed, flush=True)
assert 58 < elapsed < 66, elapsed
print("IDLE_CLOSED", flush=True)
"""
PROBE = late_dns.PROBE.split("assert client.recv")[0]

if __name__ == "__main__":
    lines = wan.run_vm(late_dns.CONFIG, late_dns.INIT, PEER, PROBE, timeout=110)
    if {"IDLE_CLOSED", "DNS_TIMEOUT_ONCE", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print(next(line for line in lines if line.startswith("IDLE_SECONDS")))
