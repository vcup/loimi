#!/usr/bin/env python3
"""Structured feed failures must preserve both snapshot and live relay."""
import feed_reject as base

cases = [
    b"proxies: [{name: edge, server: h.test, port: 443, type: future-proxy}]",
    b'{"version":1,"servers":[{"server":"h.test","server_port":443,"method":"aes-128-gcm","password":"example","plugin":"unknown"}]}',
    b"proxies: [{name: edge, server: h.test, port: 443, type: ss, plugin: obfs, plugin-opts: {mode: bad, host: h.test}}]",
]
start = base.PEER.index('b"custom+v1://')
end = base.PEER.index("json.dumps([dict(relay, port=3129)", start)
peer = base.PEER[:start] + ", ".join(map(repr, cases)) + ", " + base.PEER[end:]

if __name__ == "__main__":
    lines = base.wan.run_vm(base.CONFIG, base.INIT, peer, base.PROBE)
    expected = {f"ROUTE {i} 3128" for i in range(6)} | {"ROUTE 6 3129", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-40:]))
    print(*(line for line in lines if line in expected), sep="\n")
