#!/usr/bin/env python3
"""KVM: two independently leased LAN clients share one upstream IP."""
import subprocess
from types import SimpleNamespace
from unittest.mock import patch

import fake_proxy
import shared_dns
import wan_smoke as wan

CONFIG = shared_dns.CONFIG.replace('    default "reject"', '    rule { domain "alias.test"; action "reject"; }\n    default "reject"')
INIT = shared_dns.INIT.replace("ip link add lan0 type veth peer name eth1 netns client", """
ip link add lan0 type veth peer name uplink
ip netns add fabric
ip link set uplink netns fabric
ip -n fabric link add switch type bridge
ip -n fabric link set switch up
ip -n fabric link set uplink master switch up
ip netns add other
ip -n other link set lo up
for ns in client other; do
    ip link add port-$ns type veth peer name eth1 netns $ns
    ip link set port-$ns netns fabric
    ip -n fabric link set port-$ns master switch up
done
ip -n other link set eth1 address 02:00:00:00:14:65 up
""").replace("python3 /probe.py", """
ip netns exec other python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:65 --timeout 12 --apply
python3 /probe.py
""").replace("SHARED_CLEAN", "CLIENT_CLEAN")

PEER = shared_dns.PEER.replace('"alias.test": 3', '"alias.test": 60').replace(
    "while len(seen) < 3:", "while len(seen) < 4:"
).replace('[b"single", b"expired", b"renewed"]', '[b"A1", b"A2", b"B1", b"B2"]')

PROBE = f"TOKEN = {wan.TOKEN!r}\n" + fake_proxy.PROBE.split("fake = resolve")[0] + r"""
import http.client, json, os
from contextlib import ExitStack

ip = "10.13.0.200"
with ExitStack() as stack:
    gateway = stack.enter_context(open("/proc/self/ns/net"))
    clients = {key: stack.enter_context(open("/var/run/netns/" + ns))
               for key, ns in [("A", "client"), ("B", "other")]}
    addresses = {}

    def probe(key, stage, allowed):
        os.setns(clients[key].fileno())
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.settimeout(1)
        sock.connect((ip, 9090))
        source = sock.getsockname()[0]
        assert addresses.setdefault(key, source) == source
        assert len(set(addresses.values())) == len(addresses), addresses
        label = (key + stage).encode()
        sock.send(label)
        try:
            data = sock.recv(4096)
        except socket.timeout:
            assert not allowed, label
        else:
            assert allowed and data == label, data

    def check(good, blocked):
        os.setns(clients[good].fileno())
        assert resolve("origin.test") == ip
        probe(good, "1", True)
        probe(blocked, "unknown", False)
        # Keep the two names on distinct clients even if probe() changes namespaces.
        os.setns(clients[blocked].fileno())
        assert resolve("alias.test") == ip
        probe(blocked, "alias", False)
        probe(good, "2", True)
        print("ISOLATED", good, blocked, addresses, flush=True)

    check("A", "B")
    os.setns(gateway.fileno())
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.request("POST", "/api/v1/proxy/reload", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200 and json.loads(response.read())["generation"] == 2
    conn.close()
    check("B", "A")
"""

def dependencies(cmd, **kwargs):
    # Only extend the image builder’s read-only module dependency query.
    if cmd[0] == "modprobe" and "--show-depends" in cmd and cmd[-1] == "veth":
        cmd = [*cmd, "bridge"]
    return subprocess.check_output(cmd, **kwargs)


if __name__ == "__main__":
    builder = SimpleNamespace(**vars(subprocess))
    builder.check_output = dependencies
    with patch.object(wan, "subprocess", builder):
        lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = ("ISOLATED A B ", "ISOLATED B A ", "SHARED_WAN_OK", "CLIENT_CLEAN", "LOIMI_VM_RESULT=0")
    if not all(any(line.startswith(key) for line in lines) for key in required):
        raise SystemExit("\n".join(lines[-45:]))
    print("\n".join(line for line in lines if line.startswith(required)))
