#!/usr/bin/env python3
"""KVM: verify three-hop UDP refusals and watch both transports at every endpoint."""
import wan_smoke as wan

PEER = r"""
import select, socket, time
from pathlib import Path
listeners = {}
for address in [("192.0.2.1", p) for p in (1080, 1081, 1082)] + [("10.13.0.200", 9090)]:
    listeners[socket.create_server(address)] = ("tcp", address)
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(address)
    listeners[udp] = ("udp", address)
Path("/tmp/listening").touch()
deadline = time.monotonic() + 20
while time.monotonic() < deadline:
    done = Path("/tmp/done").exists()
    ready, _, _ = select.select(list(listeners), [], [], .25)
    assert not ready, [listeners[s] for s in ready]
    if done:
        print("CHAIN_NO_DIAL", flush=True)
        break
else:
    raise TimeoutError("missing client completion")
"""

INIT = wan.INIT.split("ip netns exec router python3")[0] + """
ip netns exec router python3 /peer.py &
observer=$!
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /probe.py before
ip netns exec client python3 /probe.py client
wait "$observer"
python3 /probe.py after
kill "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo CHAIN_UDP_CLEAN
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import json, socket, sys
from pathlib import Path
mode = sys.argv[1]
if mode == "client":
    assert Path("/tmp/listening").exists()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
        client.settimeout(2)
        assert client.sendto(b"udp-chain", ("10.13.0.200", 9090)) == 9
        try:
            client.recvfrom(4096)
        except socket.timeout:
            pass
        else:
            raise AssertionError("unexpected UDP reply")
    Path("/tmp/done").touch()
else:
    path = "/api/v1/proxy/status"
    get(path, 401)
    _, raw = get(path, 200, True)
    failure = json.loads(raw)["last_chain_failure"]
    expected = None if mode == "before" else EXPECTED
    assert failure == expected, (mode, failure)
    print("CHAIN_DIAGNOSTIC", mode, failure, flush=True)
"""


def check(first, middle, hop, stage):
    config = wan.CONFIG + f'''proxy {{
    node "first" {{ protocol "{first}"; host "192.0.2.1"; port 1080; }}
    node "middle" {{ protocol "{middle}"; host "192.0.2.1"; port 1081; }}
    node "last" {{ protocol "socks5"; host "192.0.2.1"; port 1082; }}
    chain "path" {{ hop "first"; hop "middle"; hop "last"; }}
    default "node:path"
}}
'''
    expected = {"hop": hop, "stage": stage}
    lines = wan.run_vm(config, INIT, PEER, PROBE.replace("EXPECTED", repr(expected)))
    required = {"CHAIN_NO_DIAL", "CHAIN_UDP_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required or line.startswith("CHAIN_DIAGNOSTIC")))


if __name__ == "__main__":
    check("http", "socks5", 1, "udp_unsupported")
    check("socks5", "http", 2, "udp_unsupported")
    check("socks5", "socks5", 1, "udp_chain_unsupported")
