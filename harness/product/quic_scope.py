#!/usr/bin/env python3
import fake_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "hysteria2"; host "192.0.2.1"; port 8443; sni "hidden-node.test"; password "synthetic-password"; }
    default "node:edge"
}
'''
INIT = fake_proxy.INIT.replace("loimi serve", "RUST_LOG=trace loimi serve")
PEER = r"""
import socket
with socket.socket(type=socket.SOCK_DGRAM) as server:
    server.bind(("192.0.2.1", 8443))
    server.settimeout(10)
    packet, peer = server.recvfrom(4096)
    assert len(packet) >= 1200 and peer[0] == "192.0.2.2"
    print("QUIC_SENT", flush=True)
"""
PROBE = r"""
import socket
with socket.create_connection(("10.13.0.200", 9090), timeout=8) as client:
    client.sendall(b"ping")
    try:
        assert not client.recv(1)
    except ConnectionResetError:
        pass
"""
if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if any("hidden-node.test" in line or "synthetic-password" in line for line in lines):
        raise SystemExit("QUIC node secret in console")
    if {"QUIC_SENT", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-20:]))
    print("QUIC_SCOPE_OK")
