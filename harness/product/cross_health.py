#!/usr/bin/env python3
"""EG-12: SOCKS5 and VLESS share a silent DNS target."""
import borrow_health as base
import wan_smoke as wan

PEER = base.SOCKS + r"""
b.settimeout(15)
with associate(a, True) as first, b.accept()[0] as second:
    packet, source = relay.recvfrom(512)
    assert packet[:10] == bytes.fromhex("000000010a0d00c80035")
    assert packet[12:] == query[2:]
    second.settimeout(5)
    header = bytes.fromhex("00 000102030405060708090a0b0c0d0e0f 00 02 0035 01 0a0d00c8")
    assert second.recv(len(header), socket.MSG_WAITALL) == header
    assert second.recv(2, socket.MSG_WAITALL) == len(query).to_bytes(2, "big")
    assert second.recv(len(query), socket.MSG_WAITALL)[2:] == query[2:]
    print("BOTH_SENT", flush=True)
    for control in (first, second):
        control.settimeout(8)
        assert control.recv(1) == b""
""" + base.DEPENDENCY[base.DEPENDENCY.index("with associate(a, True) as control:"):]

if __name__ == "__main__":
    wire = """
query = bytes.fromhex("142301000001000000000000 0000020001")
answer = bytes.fromhex("142381800001000100000000 0000020001 00000200010000003c0004026e7300")
"""
    config = base.CONFIG.replace("ENABLED", "false").replace('port "9000"', 'port "53"')
    config = config.replace(
        'node "b" { protocol "socks5";',
        'node "b" { protocol "vless"; password "00010203-0405-0607-0809-0a0b0c0d0e0f"; tls #false;',
    )
    client = base.DNS_CLIENT.replace("ENABLED", "False").replace("monotonic() + 6", "monotonic() + 10")
    vless = PEER.split("with associate(a, True) as control:")[0] + r"""
with b.accept()[0] as control:
    control.settimeout(5)
    assert control.recv(len(header), socket.MSG_WAITALL) == header[:-1] + b"\xc9"
    assert control.recv(len(query)+2, socket.MSG_WAITALL) == len(query).to_bytes(2,"big") + query
    control.sendall(b"\x00\x00" + len(answer).to_bytes(2,"big") + answer)
""" + "    deadline =" + PEER.rsplit("    deadline =", 1)[1]
    for protocol, peer in (("socks5", PEER), ("vless", vless)):
        if protocol == "vless":
            config = config.replace('member "a"; member "b"', 'member "b"; member "a"')
        lines = wan.run_vm(config, base.INIT, wire + peer.replace("ENABLED", "False"), wire + client)
        if {"BOTH_SENT", "DNS_POOL_OK", "DNS_CLIENT_OK", "LOIMI_VM_RESULT=0"}.difference(lines):
            raise SystemExit("\n".join(line for line in lines if "management request" not in line)[-4500:])
        print("CROSS_HEALTH_OK", protocol, flush=True)