#!/usr/bin/env python3
"""KVM: local relay port protection must not cool a healthy fallback group."""
import reload_proxy
import udp_reload_deny as base
import udp_rotation
import wan_smoke as wan

CONFIG = base.CONFIG.replace('default "node:edge"', '''node "second" { protocol "socks5"; host "192.0.2.1"; port 3129; username "fixture"; password "old"; }
    group "pool" { strategy "fallback"; member "edge"; member "second"; }
    rule { network "udp"; dscp 0; action "group:pool"; }
    default "reject"''')
PEER = udp_rotation.HELPERS + r"""
    relay, first = associate(b"old", 1080)
    old = receive(relay, b"start", header)
    assert old[1] == 45000, old
    relay.sendto(header + b"START", old)
    assert first.recv(1) == b""
    def reuse(server):
        assert select.select([listener, backup, relay], [], [], 6)[0] == [server]
        control = handshake(server, b"old")
        control.sendall(bytes([5,0,0,atyp]) + ipaddress.ip_address(node).packed + struct.pack("!H", 1080))
        return control
    for server in (listener, backup):
        assert reuse(server).recv(1) == b""
    live = reuse(listener)
    fresh = receive(relay, b"retry", header)
    assert fresh != old
    relay.sendto(header + b"late", old)
    relay.sendto(header + b"RETRY", fresh)
    wait("done")
    assert not select.select([listener, backup, relay, live], [], [], .2)[0]
    print("PRIMARY_RECOVERED", flush=True)
"""

PROBE = udp_rotation.COMMON + reload_proxy.API + r"""
from contextlib import ExitStack
import select, subprocess

def check_traffic(traffic):
    assert traffic["udp_capacity_rejections"] == traffic["udp_queue_full_drops"] == 0

def status():
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
    conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200
    data = json.load(response)
    conn.close()
    return data

def exchange(body):
    held.send(body)
    assert held.recv(512) == body.upper()

family = socket.AF_INET6 if ipv6 else socket.AF_INET
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    held = socket.socket(family, socket.SOCK_DGRAM)
    held.connect(destination)
    held.settimeout(4)
    os.setns(gateway.fileno())

ports = Path("/proc/sys/net/ipv4/ip_local_port_range")
original = ports.read_text()
with held, ExitStack() as stack:
    # Leave TCP room for control and management while exhausting UDP only.
    for port in range(45001, 45032):
        reserved = stack.enter_context(socket.socket(type=socket.SOCK_DGRAM))
        reserved.bind(("", port))
    ports.write_text("45000 45031\n")
    try:
        exchange(b"start")
        assert api("reload") == (2, False)
        held.send(b"blocked")
        deadline = time.monotonic() + 5
        while True:
            failed = status()
            if failed["last_dial_failure"] and not failed["udp_sessions"]:
                break
            assert time.monotonic() < deadline
            time.sleep(.05)
        assert failed["last_dial_failure"] == dict(network="udp", reason="relay_port_unavailable"), failed["last_dial_failure"]
        assert failed["recent_decisions"][0]["reason"] == "relay_port_unavailable"
        assert failed["recent_decisions"][0]["attempts"] == 2
        assert failed["traffic"]["udp_upload_packets"] == 1
    finally:
        ports.write_text(original)
    exchange(b"retry")
    assert not select.select([held], [], [], .2)[0]
    view = status()
    assert view["no_alive"] == 0 and view["recent_decisions"][0]["attempts"] == 1
    assert view["traffic"]["udp_upload_packets"] == view["traffic"]["udp_download_packets"] == 2
    export = json.loads(subprocess.check_output(["loimi", "proxy", "diagnostics", "--config", "/wan.kdl"], timeout=5))
    assert export["recent_decisions"] == view["recent_decisions"]
    Path("/tmp/done").touch()
    print("RECOVERED", flush=True)
"""

if __name__ == "__main__":
    for ipv6 in (False, True):
        setup = f"ipv6 = {ipv6}\nseparate = rotate_backup = False\n"
        config = CONFIG.replace('host "192.0.2.1"', 'host "2001:db8:3::1"') if ipv6 else CONFIG
        lines = wan.run_vm(config, base.INIT, setup + PEER, setup + PROBE)
        if not {"PRIMARY_RECOVERED", "RECOVERED", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("PORT_PRESSURE_OK", ipv6, flush=True)
