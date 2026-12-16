#!/usr/bin/env python3
"""KVM: DSCP reload retires both active and pending UDP associations."""
from itertools import product
import reload_proxy
import udp_reload_deny as base
import udp_rotation
import wan_smoke as wan

PEER = udp_rotation.HELPERS + r"""
    relay, active = associate(b"old", 1080)
    addr = receive(relay, b"start", header)
    relay.sendto(header + b"START", addr)
    pending = handshake(listener, b"old")
    Path("/tmp/pending").touch()
    assert receive(relay, b"kept", header) == addr
    relay.sendto(header + b"KEPT", addr)
    for control in (active, pending):
        assert control.recv(1) == b""
    Path("/tmp/released").touch()
    # Reuse the relay itself, not the retired connected source port.
    live = handshake(listener, b"new")
    live.sendall(bytes([5,0,0,atyp]) + ipaddress.ip_address(node).packed + struct.pack("!H", 1080))
    fresh = receive(relay, b"fresh", header)
    assert fresh != addr
    relay.sendto(header + b"late", addr)
    relay.sendto(header + b"FRESH", fresh)
    second, retry = associate(b"new", 1081)
    client = receive(second, b"retry", header)
    second.sendto(header + b"RETRY", client)
    wait("done")
    assert not select.select([listener, relay, second, live, retry], [], [], .2)[0]
    print("RETIRED_OK", flush=True)
"""

PROBE = udp_rotation.COMMON + reload_proxy.API + r"""
def check_traffic(traffic):
    assert traffic["udp_capacity_rejections"] == 0
    assert traffic["udp_queue_full_drops"] == 2, traffic

def status():
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
    conn.request("GET", "/api/v1/proxy/status", headers={"Authorization":"Bearer " + TOKEN})
    response = conn.getresponse()
    assert response.status == 200
    data = json.load(response)
    conn.close()
    return data

def exchange(client, body):
    client.send(body)
    assert client.recv(512) == body.upper()

family = socket.AF_INET6 if ipv6 else socket.AF_INET
level, option = (socket.IPPROTO_IPV6, socket.IPV6_TCLASS) if ipv6 else (socket.IPPROTO_IP, socket.IP_TOS)
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    held, waiting = [socket.socket(family, socket.SOCK_DGRAM) for _ in range(2)]
    for port, client in enumerate((held, waiting), 41000):
        client.bind(("", port))
        client.setsockopt(level, option, 46 << 2)
        client.connect(destination)
        client.settimeout(4)
    os.setns(gateway.fileno())
with held, waiting:
    exchange(held, b"start")
    waiting.send(b"blocked")
    wait("pending")
    # Four queued, then one counted drop proves ingress before publication.
    for i in range(5):
        waiting.send(bytes([i]))
    deadline = time.monotonic() + 4
    while not status()["traffic"]["udp_queue_full_drops"]:
        assert time.monotonic() < deadline
        time.sleep(.02)
    assert status()["udp_sessions"] == 2
    config = Path("/wan.kdl")
    config.write_text(updated.replace('"node:edge"', '"node:missing"'))
    api("reload", 409)
    exchange(held, b"kept")
    waiting.send(b"overflow")
    while status()["traffic"]["udp_queue_full_drops"] != 2:
        assert time.monotonic() < deadline
        time.sleep(.02)
    view = status()
    assert view["generation"] == 1 and view["udp_sessions"] == 2
    config.write_text(updated)
    assert api("reload") == (2, False)
    wait("released")
    assert status()["udp_sessions"] == 0
    exchange(held, b"fresh")
    exchange(waiting, b"retry")
    import select
    assert not select.select([held, waiting], [], [], .25)[0]
    view = status()
    assert len(view["recent_decisions"]) == view["udp_sessions"] == 2
    traffic = view["traffic"]
    check_traffic(traffic)
    assert traffic["udp_upload_packets"] == traffic["udp_download_packets"] == 4, traffic
    assert traffic["upload_bytes"] == traffic["download_bytes"] == 19, traffic
    Path("/tmp/done").touch()
    print("QUEUES_OK", flush=True)
"""

def config(ipv6, marked, password):
    value = base.CONFIG.replace('password "old"', f'password "{password}"')
    if ipv6:
        value = value.replace('host "192.0.2.1"', 'host "2001:db8:3::1"')
    if marked:
        value = value.replace('default "node:edge"', 'rule { network "udp"; dscp 46; action "node:edge"; }\n    default "reject"')
    return value

if __name__ == "__main__":
    for ipv6, mode in product((False, True), ("add", "remove", "retain")):
        setup = f"ipv6 = {ipv6}\nseparate = rotate_backup = False\n"
        updated = config(ipv6, mode != "remove", "new")
        lines = wan.run_vm(config(ipv6, mode != "add", "old"), base.INIT, setup + PEER,
                           setup + f"updated = {updated!r}\n" + PROBE)
        if not {"RETIRED_OK", "QUEUES_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("DSCP_RELOAD_OK", ipv6, mode, flush=True)
