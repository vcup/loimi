#!/usr/bin/env python3
"""Local source exclusions must fall through independently of destination ports."""
import source_port as base

CONFIG = base.wan.CONFIG + """proxy {
    rule { network "tcp"; source-port "23001-23008"; exclude-source-port "23004"; exclude-source-port "23006-23007"; exclude-port "9102"; action "direct"; }
    rule { network "udp"; exclude-source-port "23001-23003"; exclude-source-port "23006"; port "9101"; action "direct"; }
    rule { source-port "23001-23008"; action "reject"; }
    default "direct"
}
"""

if __name__ == "__main__":
    extra = [("tcp", 23005, 9101, True), ("tcp", 23006, 9101, False),
             ("tcp", 23007, 9101, False), ("tcp", 23008, 9101, True),
             ("udp", 23006, 9101, False), ("udp", 23007, 9101, True)]
    cases = base.CASES.replace('("udp", 23005, 9102, True)', '("udp", 23009, 9102, True)')
    cases += f"cases.extend({extra!r})\n"
    peer = cases + base.PEER.removeprefix(base.CASES)
    probe = cases + base.PROBE.removeprefix(base.CASES)
    lines = base.wan.run_vm(CONFIG, base.INIT, peer, probe)
    expected = {"SOURCE_PORT_CLIENT_OK", "SOURCE_PORT_WAN 192.0.2.2",
                "SOURCE_PORT_CLEAN", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("EXCLUDE_SOURCE_PORT_OK")
