#!/usr/bin/env python3
"""KVM: both address families share 256 UDP slots across policy reload."""
import reload_proxy
import udp_dscp
import wan_smoke as wan

CONFIG = wan.CONFIG + 'proxy { default "direct"; }\n'
INIT = udp_dscp.INIT.replace("ip netns exec client python3 /probe.py", "python3 /probe.py")
COMMON = udp_dscp.COMMON + r"""
import select, time
def endpoint(i):
    return paths[i % 2][2], 9102 if i < 2 else 9101

def payload(i, stage):
    return i.to_bytes(2, "big") + stage
"""

PEER = COMMON + r"""
servers = {}
for i in range(4):
    server = socket.socket(paths[i % 2][0], socket.SOCK_DGRAM)
    server.bind(endpoint(i))
    servers[endpoint(i)] = server
seen = {}
def echo(i, stage):
    server = servers[endpoint(i)]
    assert select.select(list(servers.values()), [], [], 12)[0] == [server], i
    packet, remote = server.recvfrom(256)
    assert packet == payload(i, stage) and remote[0] == paths[i % 2][3], (i, packet, remote)
    assert seen.setdefault(i, remote) == remote
    server.sendto(packet, remote)

for i in range(256):
    echo(i, b"A")
assert len(set(seen.values())) == 256
echo(252, b"P")
echo(254, b"B")
echo(255, b"C")
for victim in (0, 1):
    servers.pop(endpoint(victim)).close()
    Path(f"/tmp/closed-{victim}").touch()
    echo(257 - victim, b"R")
for i in range(2, 258):
    echo(i, b"Z")
seen.clear()
for i in range(2, 258):
    echo(i, b"D")
assert not select.select(list(servers.values()), [], [], .25)[0]
print("WAN_SLOTS_OK", flush=True)
"""

PROBE = COMMON + reload_proxy.API + r"""
def check_traffic(traffic):
    assert traffic["udp_queue_full_drops"] == 0, traffic

def await_counts(active, drops, refused):
    deadline = time.monotonic() + 4
    while True:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=3)
        conn.request("GET", "/api/v1/proxy/status", headers={"Authorization":"Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200
        view = json.load(response)
        conn.close()
        traffic = view["traffic"]
        check_traffic(traffic)
        actual = view["udp_sessions"], traffic["udp_capacity_rejections"], view["udp_direct_refused"]
        if actual == (active, drops, refused):
            return traffic
        assert time.monotonic() < deadline, actual
        time.sleep(.02)

def exchange(i, stage):
    message = payload(i, stage)
    clients[i].send(message)
    assert clients[i].recv(256) == message, i

clients = []
with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
    os.setns(lan.fileno())
    for i in range(258):
        sock = socket.socket(paths[i % 2][0], socket.SOCK_DGRAM)
        sock.bind((paths[i % 2][1], 41000 + i))
        sock.connect(endpoint(i))
        sock.settimeout(4)
        clients.append(sock)
    os.setns(gateway.fileno())
for i in range(256):
    exchange(i, b"A")
await_counts(256, 0, 0)
assert api("pause") == (1, True)
clients[256].send(b"paused")
exchange(252, b"P")
await_counts(256, 0, 0)
assert api("resume") == (1, False)
clients[256].send(b"over")
await_counts(256, 1, 0)
exchange(254, b"B")
assert api("reload") == (2, False)
clients[257].send(b"over")
await_counts(256, 2, 0)
exchange(255, b"C")
for victim in (0, 1):
    deadline = time.monotonic() + 4
    while not Path(f"/tmp/closed-{victim}").exists():
        assert time.monotonic() < deadline
        time.sleep(.01)
    clients[victim].send(b"err")
    await_counts(255, 2 + victim, victim + 1)
    exchange(257 - victim, b"R")
    await_counts(256, 2 + victim, victim + 1)
    if not victim:
        clients[256].send(b"over")
        await_counts(256, 3, 1)
for i in range(2, 258):
    exchange(i, b"Z")
traffic = await_counts(256, 3, 2)
assert (traffic["udp_upload_packets"], traffic["udp_download_packets"]) == (519, 517), traffic
assert (traffic["upload_bytes"], traffic["download_bytes"]) == (1557, 1551), traffic
config = Path("/wan.kdl")
config.write_text(config.read_text().replace('default "direct"',
    'rule { network "udp"; dscp 0; action "direct"; }; default "reject"'))
assert api("reload") == (3, False)
assert await_counts(0, 3, 2) == traffic
for i in range(2, 258):
    exchange(i, b"D")
traffic = await_counts(256, 3, 2)
assert (traffic["udp_upload_packets"], traffic["udp_download_packets"]) == (775, 773), traffic
assert (traffic["upload_bytes"], traffic["download_bytes"]) == (2325, 2319), traffic
assert not select.select(clients, [], [], .2)[0]
print("LAN_SLOTS_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, PEER, PROBE)
    if not {"WAN_SLOTS_OK", "LAN_SLOTS_OK", "UDP_DSCP_CLEAN", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("UDP_CAPACITY_OK")
