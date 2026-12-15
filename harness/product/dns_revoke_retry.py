#!/usr/bin/env python3
"""Hold the first upstream until subscription DNS authorization is revoked."""
import dns_proxy as base
import dns_view
import wan_smoke as wan

INIT = base.INIT.replace("ip netns exec client python3 /probe.py client", "python3 /probe.py client")
PEER = base.PEER.split("for expected in")[0].replace(
    "[192.0.2.55, 192.0.2.53]", "[192.0.2.53, 192.0.2.54]") + r"""
import time
from pathlib import Path
first = listeners[2]
listeners.append(socket.create_server(("192.0.2.53", 53)))
first.settimeout(8)
packet, client = first.recvfrom(4096)
assert dns.decode_name(packet, 12)[0] == "origin.test"
Path("/tmp/old-query").touch()
deadline = time.monotonic() + 4
while not Path("/tmp/reloaded").exists():
    assert time.monotonic() < deadline
    time.sleep(.005)
first.sendto(dns.header(packet[:2], 0x8182, 1) + packet[12:], client)
ready = select.select(listeners, [], [], 1)[0]
assert not ready, [s.getsockname() for s in ready]
print("NO_REVOKED_RETRY", flush=True)
"""

PROBE = base.PROBE.split("for name, expected in")[0] + dns_view.PROBE.split("    address = resolve")[0].replace(
    "        conn = http.client.HTTPConnection",
    "        from pathlib import Path\n        path = Path('/wan.kdl')\n"
    "        path.write_text(path.read_text().replace('import-dns #true', 'import-dns #false'))\n"
    "        conn = http.client.HTTPConnection")

def check(flags):
    lines = wan.run_vm(base.CONFIG, INIT, PEER.replace("0x8182", flags), PROBE)
    required = {"OLD_VIEW_SERVFAIL", "NO_REVOKED_RETRY", "CLEAN_DNS_PROXY", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("NO_REVOKED_RETRY", flags)


if __name__ == "__main__":
    check("0x8182")
    check("0x8380")
