#!/usr/bin/env python3
"""KVM: a SOCKS5 → HTTP chain rejects UDP before contacting either hop."""
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "first" { protocol "socks5"; host "192.0.2.1"; port 1080; }
    node "last" { protocol "http"; host "192.0.2.1"; port 3129; }
    chain "path" { hop "first"; hop "last"; }
    default "node:path"
}
'''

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

PEER = r"""
import select, socket, time
from pathlib import Path
with socket.create_server(("192.0.2.1", 1080)) as first, \
     socket.create_server(("192.0.2.1", 3129)) as second, \
     socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as direct:
    direct.bind(("10.13.0.200", 9090))
    Path("/tmp/listening").touch()
    deadline = time.monotonic() + 15
    while True:
        assert time.monotonic() < deadline
        assert not select.select([first, second, direct], [], [], .25)[0], "unexpected WAN traffic"
        if Path("/tmp/done").exists():
            break
    print("CHAIN_NO_DIAL", flush=True)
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
    expected = None if mode == "before" else {"hop": 2, "stage": "udp_unsupported"}
    assert failure == expected, (mode, failure)
    print("CHAIN_DIAGNOSTIC", mode, failure, flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    required = {"CHAIN_NO_DIAL", "CHAIN_UDP_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required or line.startswith("CHAIN_DIAGNOSTIC")))
