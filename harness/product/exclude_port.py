#!/usr/bin/env python3
"""KVM: exclude two destination sets before the next ordered rule."""
import source_port as base

CONFIG = base.wan.CONFIG + """proxy {
    rule { network "tcp"; source-port "23001-23003"; port "9100-9104"; exclude-port "9100"; exclude-port "9102-9103"; action "direct"; }
    rule { network "udp"; source-port "23004"; exclude-port "9102"; action "direct"; }
    rule { source-port "23001-23004"; action "reject"; }
    default "direct"
}
"""

if __name__ == "__main__":
    extra = [("tcp", 23001, 9100, False), ("tcp", 23002, 9103, False),
             ("tcp", 23003, 9104, True)]
    cases = base.CASES + f"cases.extend({extra!r})\n"
    peer = cases + base.PEER.removeprefix(base.CASES).replace("(9101, 9102)", "range(9100, 9105)")
    probe = cases + base.PROBE.removeprefix(base.CASES)
    lines = base.wan.run_vm(CONFIG, base.INIT, peer, probe)
    expected = {"SOURCE_PORT_CLIENT_OK", "SOURCE_PORT_WAN 192.0.2.2",
                "SOURCE_PORT_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("EXCLUDE_PORT_OK")
