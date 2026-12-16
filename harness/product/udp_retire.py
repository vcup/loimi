#!/usr/bin/env python3
"""Only a route replacement cancels pending UDP admission."""
import credential_proxy as base
import udp_rotation
import wan_smoke as wan

INIT = base.INIT.replace("ip netns exec client python3 /probe.py", """
ip netns exec client python3 /probe.py client &
client=$!
python3 /probe.py watch
wait "$client"
python3 /probe.py final""")

PEER = udp_rotation.HELPERS + r"""
    initial = entries
    def entries(version):
        if version == "new" and mode == "reject":
            return [dict(name="invalid", protocol="socks5", host=node, port=0)]
        return initial("old" if mode == "same" else version)

    threading.Thread(target=publish, daemon=True).start()
    old = handshake(listener, b"old")
    Path("/tmp/pending").touch()
    wait("queued")
    if mode != "identical":
        Path("/tmp/rotate").touch()
    wait("observed")
    if keep:
        relay = grant(old, 1080)
        a = receive(relay, b"first", header)
        relay.sendto(header + b"FIRST", a)
        assert receive(relay, b"queued", header) == a
        relay.sendto(header + b"QUEUED", a)
        live = old
    else:
        old.settimeout(2)
        assert old.recv(1) == b""
        Path("/tmp/retired").touch()
        assert select.select([listener, backup], [], [], 5)[0] == [listener]
        relay, live = associate(b"new", 1081)
    addr = receive(relay, b"retry", header)
    if keep:
        assert addr == a
    relay.sendto(header + b"RETRY", addr)
    wait("delivered")
    assert not select.select([listener, backup, relay, live], [], [], .25)[0]
    print("HANDSHAKE_OK", flush=True)
"""

PROBE = udp_rotation.COMMON + wan.MANAGEMENT.split("mime, html")[0] + r"""
def expect(body):
    packet, addr = client.recvfrom(1024)
    assert packet == body and addr[:2] == destination, (packet, addr)

if sys.argv[1] == "client":
    wait("served-old")
    with socket.socket(socket.AF_INET6 if ipv6 else socket.AF_INET, socket.SOCK_DGRAM) as client:
        client.bind(("", 41000))
        client.settimeout(10)
        client.sendto(b"first", destination)
        wait("pending")
        client.sendto(b"queued", destination)
        Path("/tmp/queued").touch()
        if keep:
            expect(b"FIRST")
            expect(b"QUEUED")
        else:
            wait("retired")
        client.sendto(b"retry", destination)
        expect(b"RETRY")
        Path("/tmp/delivered").touch()
else:
    wait("queued")
    if mode == "same":
        wait("served-new")
    if mode == "identical" and sys.argv[1] == "watch":
        snapshot = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        baseline = snapshot["subscriptions"][0]["refresh_attempts"]
    deadline = time.monotonic() + 8
    while True:
        status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
        feed, = status["subscriptions"]
        if mode == "identical" and sys.argv[1] == "watch" and feed["refresh_attempts"] < baseline + 2:
            assert time.monotonic() < deadline
            time.sleep(.1)
            continue
        if keep and bool(feed["last_error"]) == (mode == "reject"):
            assert feed["content_revision"] == (2 if mode == "same" else 1), feed["content_revision"]
            assert status["last_dial_failure"] is None, status["last_dial_failure"]
            break
        if not keep and feed["content_revision"] == 2 and status["last_dial_failure"]:
            assert status["last_dial_failure"] == dict(network="udp", reason="route_retired")
            break
        assert time.monotonic() < deadline, (feed, status["last_dial_failure"])
        time.sleep(.05)
    traffic = status["traffic"]
    packets, size = (3, 16) if keep else (1, 5)
    if sys.argv[1] == "watch":
        packets, size = 0, 0
        Path("/tmp/observed").touch()
    else:
        assert len(status["recent_decisions"]) == 1
        print("COUNTS_OK", flush=True)
    for direction in ("upload", "download"):
        assert traffic["udp_" + direction + "_packets"] == packets, traffic
        assert traffic[direction + "_bytes"] == size, traffic
    assert traffic["udp_queue_full_drops"] == status["udp_relay_refused"] == 0
"""

if __name__ == "__main__":
    from itertools import product
    for ipv6, mode in product((False, True), ("same", "identical", "reject", "publish")):
        setup = f"ipv6 = {ipv6}\nmode = {mode!r}\nkeep = mode != 'publish'\nseparate = rotate_backup = False\n"
        lines = wan.run_vm(base.CONFIG, INIT, setup + PEER, setup + PROBE)
        if not {"HANDSHAKE_OK", "COUNTS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
            raise SystemExit("\n".join(lines[-35:]))
        print("UDP_PENDING_OK", ipv6, mode, flush=True)
