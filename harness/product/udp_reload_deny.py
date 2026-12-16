#!/usr/bin/env python3
"""KVM: distinguish admission checks from revocation on UDP policy reload."""
import credential_proxy
import reload_proxy
import udp_rotation
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    node "edge" { protocol "socks5"; host "192.0.2.1"; port 3128; username "fixture"; password "old"; }
    default "node:edge"
}
'''
INIT = credential_proxy.INIT.replace("ip netns exec client python3 /probe.py", "python3 /probe.py")
PEER = udp_rotation.HELPERS + r"""
    relay, old = associate(b"old", 1080)
    addr = receive(relay, b"start", header)
    relay.sendto(header + b"START", addr)
    assert receive(relay, b"held", header) == addr
    relay.sendto(header + b"HELD", addr)
    wait("release")
    old.close()
    assert not select.select([listener, relay], [], [], .3)[0]
    Path("/tmp/quiet").touch()
    fresh, control = associate(b"new", 1081)
    client = receive(fresh, b"again", header)
    fresh.sendto(header + b"AGAIN", client)
    wait("done")
    assert not select.select([listener, relay, fresh, control], [], [], .2)[0]
    print("ADMISSION_OK", flush=True)
"""

PROBE = udp_rotation.COMMON + reload_proxy.API + r"""
def check_traffic(traffic):
    assert traffic["udp_queue_full_drops"] == traffic["udp_capacity_rejections"] == 0

def status():
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
    conn.request("GET", "/api/v1/proxy/status", headers={"Authorization":"Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200
    data = json.load(response)
    conn.close()
    return data

def until(predicate):
    deadline = time.monotonic() + 5
    while True:
        view = status()
        if predicate(view):
            return view
        assert time.monotonic() < deadline, (view["udp_sessions"], view["recent_decisions"])
        time.sleep(.03)

def exchange(body):
    held.send(body)
    assert held.recv(512) == body.upper()

def denied(sock, count):
    sock.send(b"denied")
    view = until(lambda s: len(s["recent_decisions"]) == count)
    assert view["last_dial_failure"] == dict(network="udp", reason=reason), view["last_dial_failure"]
    assert view["recent_decisions"][0]["reason"] == reason
    try:
        raise AssertionError(sock.recv(512))
    except socket.timeout:
        pass

config = Path("/wan.kdl")
original = config.read_text()
family = socket.AF_INET6 if ipv6 else socket.AF_INET
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    held, other_client = [socket.socket(family, socket.SOCK_DGRAM) for _ in range(2)]
    for port, client in enumerate((held, other_client), 41000):
        client.bind(("", port))
        client.connect(destination)
        client.settimeout(.7)
    os.setns(gateway.fileno())
with held, other_client:
    exchange(b"start")
    node = "2001:db8:3::1" if ipv6 else "192.0.2.1"
    address = node if endpoint else destination[0]
    key = "deny-endpoint" if endpoint else "deny-target"
    reason = "endpoint_denied" if endpoint else "target_denied"
    rule = f'{key} "{address}/{128 if ipv6 else 32}"\n    default'
    config.write_text(original.replace("    default", "    " + rule))
    assert api("reload") == (2, False)
    denied(other_client, 1)
    exchange(b"held")
    Path("/tmp/release").touch()
    until(lambda s: s["udp_sessions"] == 0)
    denied(held, 2)
    wait("quiet")
    assert status()["traffic"]["udp_upload_packets"] == 2
    config.write_text(original.replace('password "old"', 'password "new"'))
    assert api("reload") == (3, False)
    exchange(b"again")
    traffic = status()["traffic"]
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 3, traffic
    assert traffic["upload_bytes"] == traffic["download_bytes"] == 14, traffic
    Path("/tmp/done").touch()
    print("SAME_TUPLE_OK", flush=True)
"""

if __name__ == "__main__":
    from itertools import product
    for ipv6, endpoint in product((False, True), repeat=2):
        setup = f"ipv6 = {ipv6}\nendpoint = {endpoint}\nseparate = rotate_backup = False\n"
        config = CONFIG.replace('host "192.0.2.1"', 'host "2001:db8:3::1"') if ipv6 else CONFIG
        lines = wan.run_vm(config, INIT, setup + PEER, setup + PROBE)
        if not {"ADMISSION_OK", "SAME_TUPLE_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-32:]))
        print("UDP_RELOAD_DENY_OK", ipv6, endpoint, flush=True)
