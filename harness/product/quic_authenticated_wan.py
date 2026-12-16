#!/usr/bin/env python3
"""Optional KVM transport interop using the two prebuilt loopback Go fixtures."""
import json
from itertools import product
from pathlib import Path
import subprocess
import tempfile
import wan_smoke as wan

INIT = wan.INIT.split("if ip -n router route get")[0] + r"""
ip addr add 192.0.2.2/24 dev wan0
ip -6 addr add 2001:db8:3::2/64 dev wan0 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev edge nodad
ip netns exec router python3 /peer.py &
pid=$!
python3 /probe.py
wait "$pid"
"""

COMMON = r"""
from pathlib import Path
import subprocess, time
def wait(name):
    deadline = time.monotonic() + 22
    while not Path("/tmp/loimi-quic-guest/" + name).exists():
        assert time.monotonic() < deadline, name
        time.sleep(.01)
prefix = "2001:db8:3::" if ipv6 else "192.0.2."
"""

PROBE = COMMON + r"""
import os
os.environ["LOIMI_QUIC_GUEST"] = "v6" if ipv6 else "v4"
test = subprocess.Popen(["/usr/bin/quic-test", "--ignored", "--exact", case])
mask = "/64" if ipv6 else "/24"
for signal, ready, old, new in [("change", "changed", "2", "3"), ("idle", "withdrawn", "3", "4")]:
    wait(signal)
    subprocess.run(["ip", "addr", "del", prefix + old + mask, "dev", "wan0"], check=True)
    subprocess.run(["ip", "addr", "add", prefix + new + mask, "dev", "wan0"] + (["nodad"] if ipv6 else []), check=True)
    Path("/tmp/loimi-quic-guest/" + ready).touch()
assert test.wait(timeout=20) == 0
Path("/tmp/loimi-quic-guest/done").touch()
"""

PEER = COMMON + r"""
import select, socket
wait("start")
args = ["/usr/bin/" + server, "/tmp/loimi-quic-guest/cert", "/tmp/loimi-quic-guest/key", "127.0.0.1:0"]
if server == "hy-dual-server":
    go = subprocess.Popen(args + ["/tmp/loimi-quic-guest/addr"])
    wait("addr")
    address = Path("/tmp/loimi-quic-guest/addr").read_text().strip()
else:
    go = subprocess.Popen(args, stdout=subprocess.PIPE, text=True)
    address = go.stdout.readline().strip()
assert address.startswith("127.0.0.1:"), address
endpoint = ("127.0.0.1", int(address.split(":")[1]))
edge = socket.socket(socket.AF_INET6 if ipv6 else socket.AF_INET, socket.SOCK_DGRAM)
edge.bind((prefix + "1", 8443))
echo = socket.socket(type=socket.SOCK_DGRAM)
echo.bind(("127.0.0.1", 9091))
listener = socket.create_server(("127.0.0.1", 9091))
Path("/tmp/loimi-quic-guest/ready").touch()
links, received = {}, []
streams, delivered = [], []
deadline = time.monotonic() + 23
while not Path("/tmp/loimi-quic-guest/done").exists():
    assert time.monotonic() < deadline
    for sock in select.select([edge, echo, listener, *streams, *links.values()], [], [], .05)[0]:
        if sock is listener:
            conn, peer = listener.accept()
            assert peer[0] == "127.0.0.1"
            streams.append(conn)
            delivered.append(b"")
            continue
        if sock in streams:
            index = streams.index(sock)
            data = sock.recv(4096)
            assert data
            delivered[index] += data
            sock.sendall(data.upper())
            continue
        packet, peer = sock.recvfrom(65536)
        if sock is edge:
            assert not Path("/tmp/loimi-quic-guest/withdrawn").exists(), peer
            assert peer[0] == prefix + ("3" if Path("/tmp/loimi-quic-guest/changed").exists() else "2"), peer
            if peer not in links:
                links[peer] = socket.socket(type=socket.SOCK_DGRAM)
                links[peer].connect(endpoint)
            links[peer].send(packet)
        elif sock is echo:
            received.append(packet)
            echo.sendto(packet.upper(), peer)
        else:
            edge.sendto(packet, next(src for src, link in links.items() if link is sock))
go.terminate()
go.wait(timeout=3)
assert received == [b"before", b"after"], received
assert delivered == received, delivered
assert [addr[0] for addr in links] == [prefix + "2", prefix + "2", prefix + "3", prefix + "3"], links
print("RENEWED_OK", flush=True)
"""


def main():
    cargo = subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "loimi-core", "--lib",
                            "--no-run", "--message-format=json"], cwd=wan.ROOT, check=True, text=True, stdout=subprocess.PIPE)
    tests, = [item["executable"] for item in map(json.loads, cargo.stdout.splitlines()) if item.get("executable")]
    with tempfile.TemporaryDirectory(dir=wan.ROOT / "target") as tmp:
        binary = Path(tmp) / "quic-test"
        subprocess.run(["strip", "-o", binary, tests], check=True)
        fixtures = [("hy-go/hy-dual-server", "hy_interop::official_go_tcp_udp"),
                    ("tuic-go/dual-server", "tuic_interop::sing_quic_tuic_tcp_native_udp")]
        for (path, name), ipv6 in product(fixtures, (True, False)):
            server = wan.ROOT / "target" / path
            assert server.is_file(), server
            setup = f"ipv6 = {ipv6}\nserver = {server.name!r}\ncase = 'proxy::{name}'\n"
            lines = wan.run_vm(wan.CONFIG, INIT, setup + PEER, setup + PROBE, extra_binaries=[binary, server])
            if not {"RENEWED_OK", "LOIMI_VM_RESULT=0"}.issubset(lines) or not any("1 passed;" in s for s in lines):
                raise SystemExit("\n".join(lines[-32:]))
            print("QUIC_AUTH_RENEWED", name, ipv6, flush=True)


if __name__ == "__main__":
    main()
