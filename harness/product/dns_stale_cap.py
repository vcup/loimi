#!/usr/bin/env python3
"""An expired short answer must still respect its domain reply ceiling."""
import dns_stale as base

if __name__ == "__main__":
    init = base.fake_proxy.INIT.replace('wait "$observer"', 'kill "$observer"')
    settings = 'stale-if-timeout 60; fixed-ttl { domain-suffix "stale.test"; seconds 7; }'
    config = base.wan.CONFIG.replace("dns {", "dns {\n" + settings + "\n")
    lines = base.wan.run_vm(config, init, base.PEER, 'case = "replace"\n' + base.PROBE)
    if {"STALE_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print(*(line for line in lines if line.startswith("STALE ")), sep="\n")
