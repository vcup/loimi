#!/usr/bin/env python3
"""Two identical URI feeds, only one local MPTCP grant."""
import mptcp_bound as bound
import dns_proxy
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    subscription "free" { url "http://192.0.2.1:8088/a"; interval-secs 3600; allow-mptcp #true; }
    subscription "plain" { url "http://192.0.2.1:8088/b"; interval-secs 3600; }
    rule { port "9090"; action "group:free"; }
    rule { port "9091"; action "group:plain"; }
    default "reject"
}
'''
INIT = bound.INIT.split("if loimi config check")[0] + "ip link add wan1" + bound.INIT.split("ip link add wan1")[1]
INIT = INIT.replace("ip netns exec client python3 /probe.py client",
    "python3 /probe.py ready\nip netns exec client python3 /probe.py client")
PROBE = dns_proxy.PROBE.split("for name, expected in")[0] + bound.PROBE
PEER = bound.PEER.replace('    Path("/tmp/listening").touch()', r'''
    with socket.create_server(("192.0.2.1", 8088)) as http:
        http.settimeout(8)
        Path("/tmp/listening").touch()
        for _ in range(2):
            conn, _ = http.accept()
            with conn, conn.makefile("rb") as stream:
                while stream.readline() not in (b"", b"\r\n"):
                    pass
                body = b"http://192.0.2.1:3128?mptcp=true#edge"
                conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                             + str(len(body)).encode() + b"\r\n\r\n" + body)
''')

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    flows = [line for line in lines if line.startswith("SUBFLOWS ")]
    if len(flows) != 2 or {"RESOURCE_CLEAN", "LOIMI_VM_RESULT=0"}.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    assert "198.51.100.2" in flows[0].split() and "198.51.100.2" not in flows[1].split(), flows
    print("\n".join(flows))
