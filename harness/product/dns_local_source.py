#!/usr/bin/env python3
"""Query the LAN listener from another address owned by the gateway."""
import dns_bootstrap as base
import wan_smoke as wan

INIT = base.INIT.replace("ip netns exec client python3 /probe.py client",
    "python3 /probe.py local\n"
    "ip addr add 10.14.0.199/32 dev lan0\nsleep 1\npython3 /probe.py alias\n"
    "ip addr del 10.14.0.199/32 dev lan0\nsleep 1\n"
    "ip -n client addr add 10.14.0.199/32 dev eth1\nip netns exec client python3 /probe.py moved\n"
    "ip netns exec client python3 /probe.py client")
PROBE = base.PROBE.replace('address = resolve("proxy.test")', r'''
if sys.argv[1] in ("local", "alias", "moved"):
    with socket.socket(type=socket.SOCK_DGRAM) as s:
        s.bind(("192.0.2.2" if sys.argv[1] == "local" else "10.14.0.199", 0))
        s.settimeout(4)
        s.connect(("10.14.0.1", 53))
        s.send(dns.header(b"ab", 0x0100, 1) + dns.encode_name("proxy.test") + bytes.fromhex("00010001"))
        answer = s.recv(4096)
        address = socket.inet_ntoa(answer[-4:])
        print("LOCAL_SOURCE", address, flush=True)
        assert address == ("192.0.2.54" if sys.argv[1] == "moved" else "192.0.2.53")
    sys.exit(0)
address = resolve("proxy.test")
''')

if __name__ == "__main__":
    lines = wan.run_vm(base.CONFIG, INIT, base.PEER, PROBE)
    required = {"LOCAL_SOURCE 192.0.2.53", "LAN_HOSTS 192.0.2.54", "NODE_CONNECT 192.0.2.53", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("LOCAL_SOURCE_OK")
