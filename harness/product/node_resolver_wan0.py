#!/usr/bin/env python3
"""KVM: resolve a subscription via the WAN being configured during boot."""
import node_resolver as fixture
import wan_smoke as wan


def primary(text):
    return text.replace("198.51.100.", "192.0.2.").replace("wan1", "wan0")


CONFIG = primary(fixture.CONFIG)
INIT = wan.INIT.split("ip netns exec router python3")[0] + r"""
ip netns exec router python3 /peer.py &
observer=$!
python3 /probe.py listening
ip -4 -o address show dev wan0
ip -4 route get 192.0.2.1 oif wan0 || echo WAN_ROUTE_PENDING
loimi serve --config /wan.kdl --start-lan &
pid=$!
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
ip -4 -o address show dev wan0
ip -4 route get 192.0.2.1 oif wan0
python3 -c 'import time; print("WAN_READY", time.monotonic(), flush=True)'
ip netns exec client python3 /probe.py client
wait "$observer"
kill -TERM "$pid"
wait "$pid"
python3 /tcx.py lan0 ingress 0
echo WAN0_CLEAN
"""

TRACE = r"""
import threading, time
tap = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
tap.bind(("edge", 0))
def trace():
    while True:
        frame = tap.recv(2048)
        if frame[12:14] != b"\x08\x00" or frame[30:34] != socket.inet_aton("192.0.2.1"):
            continue
        if frame[26:30] != socket.inet_aton("192.0.2.2"):
            print("BORROWED_SOURCE", socket.inet_ntoa(frame[26:30]), flush=True)
        if frame[23] == 6 and frame[36:38] == struct.pack("!H", 8088) and frame[47] & 2:
            print("SUB_SYN", socket.inet_ntoa(frame[26:30]), time.monotonic(), flush=True)
threading.Thread(target=trace, daemon=True).start()
print("HTTP_READY", time.monotonic(), flush=True)
"""
PEER = primary(fixture.PEER).replace('open("/tmp/listening"', TRACE + 'open("/tmp/listening"')

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, fixture.PROBE)
    expected = {"AUTHORIZED_DNS_ONLY", "RESOLVED_CONNECT", "WAN0_CLEAN", "LOIMI_VM_RESULT=0"}
    syn = [line.split() for line in lines if line.startswith("SUB_SYN ")]
    ready = [float(line.split()[1]) for line in lines if line.startswith("HTTP_READY ")]
    if (expected.difference(lines) or not ready or not syn
            or any(line.startswith("BORROWED_SOURCE ") for line in lines)
            or any(row[1] != "192.0.2.2" for row in syn)
            or float(syn[0][2]) - ready[0] > 10):
        raise SystemExit("\n".join(lines[-60:]))
    print("\n".join(lines[-25:]))