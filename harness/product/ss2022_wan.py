#!/usr/bin/env python3
"""KVM: SS2022 client session renewal on bound WAN source replacement."""
import base64
from itertools import product
from pathlib import Path
import subprocess
import tempfile
import wan_proxy_mtu as base
import wan_smoke as wan

PEER = r"""
import os
os.execl("/usr/bin/ss2022_wan_peer", "ss2022_wan_peer", method, "v6" if ipv6 else "v4")
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, subprocess, time, select

def status():
    return json.loads(get("/api/v1/proxy/status", 200, True)[1])

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    client = socket.socket(type=socket.SOCK_DGRAM)
    client.settimeout(5)
    client.connect(("10.13.0.200", 9091))
    os.setns(gateway.fileno())

def exchange(body):
    client.send(body)
    assert client.recv(256) == body.upper()

exchange(b"before")
prefix, mask = ("2001:db8:3::", "/64") if ipv6 else ("198.51.100.", "/24")
subprocess.run(["ip", "addr", "del", prefix + "2" + mask, "dev", "wan1"], check=True)
subprocess.run(["ip", "addr", "add", prefix + "3" + mask, "dev", "wan1"] + (["nodad"] if ipv6 else []), check=True)
client.send(b"stale")
deadline = time.monotonic() + 3
while status()["udp_sessions"]:
    assert time.monotonic() < deadline
    time.sleep(.03)
exchange(b"retry")
exchange(b"again")
assert not select.select([client], [], [], .2)[0]
traffic = status()["traffic"]
assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 3, traffic
assert traffic["upload_bytes"] == traffic["download_bytes"] == 16, traffic
print("CLIENT_SESSION_OK", flush=True)
"""

def run(binary, method, ipv6):
    key = base64.b64encode(bytes([42]) * (16 if "128" in method else 32)).decode()
    config = base.CONFIG.replace('node "small" { protocol "socks5";',
                                 f'node "small" {{ protocol "shadowsocks"; cipher "{method}"; password "{key}";')
    init = base.INIT
    if ipv6:
        config = config.replace("198.51.100.1", "2001:db8:3::1")
        init = init.replace("ip netns exec router python3 /peer.py", """
ip -6 addr add 2001:db8:3::2/64 dev wan1 nodad
ip -n router -6 addr add 2001:db8:3::1/64 dev second nodad
ip netns exec router python3 /peer.py""")
    setup = f"ipv6 = {ipv6}\nmethod = {method!r}\n"
    lines = wan.run_vm(config, init, setup + PEER, setup + PROBE, extra_binaries=[binary])
    if not {"SESSION_OK", "CLIENT_SESSION_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-32:]))
    print("SS2022_WAN_OK", method, ipv6, flush=True)


if __name__ == "__main__":
    name = "ss2022_wan_peer"
    subprocess.run(["cargo", "build", "--offline", "--locked", "-p", "loimi-core", "--example", name],
                   cwd=wan.ROOT, check=True)
    with tempfile.TemporaryDirectory(dir=wan.ROOT / "target") as tmp:
        helper = Path(tmp) / name
        subprocess.run(["strip", "-o", helper, wan.ROOT / "target/debug/examples" / name], check=True)
        for cipher, ipv6 in product(("aes-128-gcm", "aes-256-gcm", "chacha20-poly1305"), (True, False)):
            run(helper, "2022-blake3-" + cipher, ipv6)
