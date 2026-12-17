"""Exercise wan_lab routing and the product quota CLI in disposable Linux namespaces."""

import errno
import json
import tempfile
from pathlib import Path
import os
import socket
import subprocess
import sys
from contextlib import ExitStack
from select import select

debug = Path(__file__).resolve().parents[1] / "target/debug"
binary = Path(os.environ.get("LOIMI_TEST_BINARY", debug / "loimi"))
lab = Path(os.environ.get("LOIMI_WAN_LAB", debug / "examples/wan_lab"))
for executable in (binary, lab):
    if not executable.is_absolute() or not executable.is_file() or not os.access(executable, os.X_OK):
        raise SystemExit(f"Expected an absolute path to an executable: {executable}")

CLIENT = ("192.0.2.2", 40000)
GATEWAY = ("192.0.2.1", 5300)


def ip(*args):
    subprocess.run(["ip", *args], check=True, timeout=5)


def measure_queries(senders, dns, resolver, query):
    count = 32
    for seq in range(count):
        for slot, sender in enumerate(senders):
            sender.sendto(bytes((slot, seq)) + query[2:], resolver)
        for slot, receiver in enumerate((2, 0, 1)):
            packet, origin = dns[receiver].recvfrom(128)
            assert origin == senders[slot].getsockname()
            assert packet == bytes((slot, seq)) + query[2:]
    assert not select(dns, [], [], 0.2)[0]
    print(f"PASS {count} ordered DNS queries per WAN")


def namespace(stack):
    os.unshare(os.CLONE_NEWNET)
    fd = os.open("/proc/self/ns/net", os.O_RDONLY)
    stack.callback(os.close, fd)
    return fd


def endpoint(stack, device, address):
    ip("addr", "add", address[0] + "/24", "dev", device)
    ip("link", "set", device, "up")
    sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
    sock.settimeout(2)
    sock.bind(address)
    return sock


def quota(directory, *args):
    cmd = [binary, "-o", "json", "quota", "--state-dir", directory, *args]
    return json.loads(subprocess.check_output(cmd, stdin=subprocess.DEVNULL, timeout=5))


def add_limits(directory, line):
    for scope in ("sim", "outlet", "group"):
        quota(directory, "add", scope, str(line), "--soft", "80", "--hard", "100")


def lab_counters(directory, **request):
    cmd = [lab, "--state-dir", directory, "quota"]
    return json.loads(subprocess.check_output(cmd, input=json.dumps(request).encode(), timeout=5))


def exercise_policy(directory, clients, gateways, phase, failed):
    primary = failed if failed is not None else phase // 2
    backup = (primary + 1) % 3
    rule = dict(source="192.0.2.0/24", target="192.0.2.1/32",
                primary=[primary], fallback=[], **{"class": "backup"})
    links = [dict(generation=1, weight=1, ipv4=i != failed, ipv6=False, allowed=True,
                  remaining_bytes=512, roaming=False, allow_roaming=False) for i in range(3)]
    request = dict(source=CLIENT[0], target=GATEWAY[0], rules=[rule], links=links,
                   flow={"new": {"ticket": 0}}, **{"class": "backup"})
    for allow in (False, True):
        rule["fallback"] = [backup] if allow else []
        decision = json.loads(subprocess.check_output(
            [lab, "--state-dir", directory, "policy"],
            input=json.dumps(request).encode(), timeout=5))
        if failed is not None and not allow:
            if decision != dict(decision="deny", reason="unavailable"):
                raise AssertionError(decision)
            continue
        slot = primary if failed is None else backup
        if decision != dict(decision="select", slot=slot, fallback=failed is not None):
            raise AssertionError(decision)
        packet = bytes([phase, slot, allow])
        clients[decision["slot"]].sendto(packet, GATEWAY)
        if gateways[slot].recvfrom(64) != (packet, CLIENT):
            raise AssertionError("incorrect policy destination")


def endpoint6(stack, device, addr):
    ip("-6", "addr", "add", addr + "/64", "dev", device, "nodad")
    sock = stack.enter_context(socket.socket(socket.AF_INET6, socket.SOCK_DGRAM))
    sock.settimeout(3)
    sock.bind((addr, 5400))
    return sock


def forwarded(stack, directory):
    router = namespace(stack)
    lan = namespace(stack)
    source = ("198.51.100.2", 45000)
    ip("link", "add", "client", "type", "veth", "peer", "name", "lan")
    ip("link", "set", "lan", "netns", f"/proc/{os.getpid()}/fd/{router}")
    client = endpoint(stack, "client", source)
    senders = [client] + [endpoint(stack, "client", (f"198.51.100.{i}", 45000)) for i in (3, 4)]
    client6 = endpoint6(stack, "client", "2001:db8:1::2")
    ip("-6", "route", "add", "default", "via", "2001:db8:1::1")
    ip("route", "add", "default", "via", "198.51.100.1")
    os.setns(router, os.CLONE_NEWNET)
    endpoint(stack, "lan", ("198.51.100.1", 45001))
    Path("/proc/sys/net/ipv4/ip_forward").write_text("1\n")
    peers = []
    endpoint6(stack, "lan", "2001:db8:1::1")
    Path("/proc/sys/net/ipv6/conf/all/forwarding").write_text("1\n")
    peers6 = []
    dns = []
    resolver = ("203.0.113.53", 53)
    for i in range(3):
        peer = namespace(stack)
        dev = f"wan{i}"
        ip("link", "add", "gw", "type", "veth", "peer", "name", dev)
        ip("link", "set", dev, "netns", f"/proc/{os.getpid()}/fd/{router}")
        peers.append(endpoint(stack, "gw", GATEWAY))
        ip("addr", "add", resolver[0] + "/32", "dev", "gw")
        server = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        server.bind(resolver)
        server.settimeout(3)
        dns.append(server)
        peers6.append(endpoint6(stack, "gw", "2001:db8:2::1"))
        # Let this isolated sink receive packets without a reverse path.
        for interface in ("all", "gw"):
            Path(f"/proc/sys/net/ipv4/conf/{interface}/rp_filter").write_text("0")
        for target in ("198.51.100.2", "2001:db8:1::2"):
            lookup = subprocess.run(["ip", "route", "get", target], capture_output=True, env=dict(os.environ, LC_ALL="C"))
            assert lookup.returncode and b"Network is unreachable" in lookup.stderr
        os.setns(router, os.CLONE_NEWNET)
        ip("link", "set", dev, "up")
        ip("addr", "add", f"192.0.2.{i+2}/24", "dev", dev, "noprefixroute")
        ip("-6", "addr", "add", f"2001:db8:2::{i+2}/64", "dev", dev, "noprefixroute", "nodad")
    command = [lab, "--state-dir", directory, "isolated-route"]
    for fd in (None, lan):
        env = os.environ.copy()
        env.pop("LOIMI_WAN_ROUTER_FD", None)
        if fd is not None:
            env["LOIMI_WAN_ROUTER_FD"] = str(fd)
        denied = subprocess.run(command, input=b'{"op":"clear"}', env=env, capture_output=True, timeout=5)
        assert denied.returncode and b"lab " in denied.stderr
    os.environ["LOIMI_WAN_ROUTER_FD"] = str(router)
    for i in range(3):
        rule = {"source": "198.51.100.0/24", "target": "192.0.2.1/32", "class": "backup",
                "primary": [i], "fallback": []}
        links = [dict(generation=1, weight=1, ipv4=True, ipv6=False, allowed=True,
                      remaining_bytes=512, roaming=False, allow_roaming=False) for _ in peers]
        request = {"source": source[0], "target": GATEWAY[0], "class": "backup",
                   "flow": {"new": {"ticket": 0}}, "rules": [rule], "links": links}
        for mode in ("primary", "deny", "backup", "recover"):
            if mode == "recover":
                ip("link", "set", f"wan{i}", "up")
                links[i]["ipv4"] = True
            if mode == "deny":
                ip("route", "replace", "default", "dev", f"wan{(i+1)%3}")
                ip("link", "set", f"wan{i}", "down")
                client.sendto(b"before-reconcile", GATEWAY)
                assert not select(peers, [], [], 0.2)[0], "unexpected main table fallback"
                links[i]["ipv4"] = False
            if mode == "backup":
                rule["fallback"] = [(i+1)%3]
            if i == 0 and mode == "primary":
                for stage in ("pending", "json"):
                    blocked = Path(directory) / f"wan-route.{stage}.tmp"
                    blocked.mkdir()
                    run = subprocess.run(command, input=json.dumps(request).encode(), capture_output=True)
                    assert run.returncode != 0
                    installed = b"24100" in subprocess.check_output(["ip", "-4", "rule"])
                    assert installed == (stage == "json")
                    blocked.rmdir()
                ip("route", "add", "unreachable", "203.0.113.8", "table", "24100")
                run = subprocess.run(command, input=json.dumps(request).encode(), capture_output=True)
                assert run.returncode and b"requires review" in run.stderr
                ip("route", "del", "unreachable", "203.0.113.8", "table", "24100")
            decision = json.loads(subprocess.check_output(
                command, input=json.dumps(request).encode(), timeout=5))
            if mode == "deny":
                assert decision["decision"] == "deny"
            else:
                slot = decision["slot"]
                assert slot == ((i+1)%3 if mode == "backup" else i)
            if mode == "primary":
                query6 = dict(request, source="2001:db8:1::2", target="2001:db8:2::1",
                              rules=[dict(rule, source="2001:db8:1::/64", target="2001:db8:2::1/128")])
                ip("-6", "route", "replace", "default", "dev", f"wan{(i+1)%3}")
                for healthy in (True, False):
                    query6["links"] = [dict(link, ipv6=healthy) for link in links]
                    choice = json.loads(subprocess.check_output(
                        command, input=json.dumps(query6).encode(), timeout=5))
                    client6.sendto(b"v6", (query6["target"], 5400))
                    if healthy:
                        assert choice["slot"] == i
                        data, addr = peers6[i].recvfrom(64)
                        assert data == b"v6" and addr[0] == query6["source"]
                    else:
                        assert choice["decision"] == "deny"
                    assert not select(peers6, [], [], 0.2)[0]
            msg = f"{i}-{mode}".encode()
            client.sendto(msg, GATEWAY)
            if mode != "deny":
                assert peers[slot].recvfrom(64) == (msg, source)
            assert not select(peers, [], [], 0.2)[0]
        print(f"PASS forwarded primary={i} deny backup={(i+1)%3} recovered={i}")
    clear = command
    subprocess.run(clear, input=b'{"op":"clear","family":6}', check=True)
    for args in [["rule", "show"], ["route", "show", "table", "all"]]:
        snapshot = subprocess.check_output(["ip", "-6", "-N", *args])
        assert b"24100" not in snapshot and b"24101" not in snapshot
    ip("route", "add", "unreachable", "203.0.113.5", "table", "24100")
    result = subprocess.run(clear, input=b'{"op":"clear"}', capture_output=True)
    assert result.returncode and b"ownership changed" in result.stderr
    ip("route", "del", "unreachable", "203.0.113.5", "table", "24100")
    state = Path(directory) / "wan-route.json"
    snapshot = json.loads(state.read_text())
    original = snapshot["routes"][0]["dev"]
    other = "wan1" if original != "wan1" else "wan0"
    ip("route", "replace", GATEWAY[0], "dev", other, "table", "24100")
    result = subprocess.run(clear, input=b'{"op":"clear"}', capture_output=True, timeout=5)
    assert result.returncode and b"ownership changed" in result.stderr
    ip("route", "replace", GATEWAY[0], "dev", original, "table", "24100")
    state.write_text(json.dumps(dict(snapshot, clearing=True)))
    ip("rule", "del", "priority", "24100")
    for _ in range(2):
        subprocess.run(clear, input=b'{"op":"clear"}', check=True)
    for args in [["rule", "show"], ["route", "show", "table", "all"]]:
        snapshot = subprocess.check_output(["ip", "-4", "-N", *args])
        assert b"24100" not in snapshot and b"24101" not in snapshot
    route = [lab, "--state-dir", directory, "route"]
    def invoke(obj):
        return json.loads(subprocess.check_output(route, input=json.dumps(obj).encode(), timeout=5))
    rule.update(primary=[0], fallback=[])
    plan = dict(op="preview", interfaces=["wan2", "wan0", "wan1"], policy=request)
    preview = invoke(plan)
    assert not state.exists() and b"24100" not in subprocess.check_output(["ip", "-4", "rule"])
    ip("link", "set", "wan2", "down")
    stale = subprocess.run(route, input=json.dumps(dict(plan, op="apply", confirm=preview)).encode(), capture_output=True)
    assert stale.returncode and b"observation changed" in stale.stderr
    ip("link", "set", "wan2", "up")
    assert invoke(dict(plan, op="apply", confirm=invoke(plan)))["slot"] == 0
    before_repeat = state.stat()
    invoke(dict(plan, op="apply", confirm=invoke(plan)))
    assert state.stat().st_ino == before_repeat.st_ino
    client.sendto(b"planned", GATEWAY)
    assert peers[2].recvfrom(64) == (b"planned", source)
    clean = dict(op="preview", interfaces=[], policy={"op":"clear"})
    assert invoke(dict(clean, op="apply", confirm=invoke(clean)))["cleared"]
    assert not state.exists()
    print("PASS preview, stale link rejection, remapped egress, clear")
    query = bytes.fromhex("001201000001000000000000036c616204746573740000010001")
    request["target"] = resolver[0]
    rule["target"] = resolver[0] + "/32"
    plan["gateways"] = [GATEWAY[0]] * 3
    for i in range(3):
        ip("route", "add", "192.0.2.1/32", "dev", f"wan{i}", "metric", str(100+i))
    main = ["ip", "-j", "-4", "route", "show", "table", "main"]
    baseline = subprocess.check_output(main)
    for slot, receiver in enumerate([2, 0, 1]):
        obsolete = invoke(clean)
        rule.update(primary=[slot], fallback=[])
        links[slot]["ipv4"] = True
        assert invoke(dict(plan, op="apply", confirm=invoke(plan)))["slot"] == slot
        stale = subprocess.run(route, input=json.dumps(dict(clean, op="apply", confirm=obsolete)).encode(), capture_output=True)
        assert stale.returncode and b"observation changed" in stale.stderr
        client.sendto(query, resolver)
        assert dns[receiver].recvfrom(128) == (query, source)
        assert not select(dns, [], [], 0.1)[0]
        assert subprocess.check_output(main) == baseline
    assert invoke(dict(clean, op="apply", confirm=invoke(clean)))["cleared"]
    print("PASS explicit gateway and isolated DNS queries")
    for slot, sender in enumerate(senders):
        rule.update(primary=[slot], fallback=[])
        request["source"] = sender.getsockname()[0]
        instance = dict(plan, instance=slot+1)
        invoke(dict(instance, op="apply", confirm=invoke(instance)))
        duplicate = subprocess.run(route, input=json.dumps(dict(plan, instance=4)).encode(), capture_output=True)
        assert duplicate.returncode and b"already bound" in duplicate.stderr
    measure_queries(senders, dns, resolver, query)
    for active in ((0, 1, 2), (0, 2)):
        for slot in active:
            senders[slot].sendto(query, resolver)
        for slot in active:
            receiver = [2, 0, 1][slot]
            packet, origin = dns[receiver].recvfrom(128)
            assert packet == query and origin == senders[slot].getsockname()
        for slot in ([1] if len(active)==3 else active):
            cleanup = dict(clean, instance=slot+1)
            assert invoke(dict(cleanup, op="apply", confirm=invoke(cleanup)))["cleared"]
    assert subprocess.check_output(main) == baseline
    print("PASS concurrent route instances and independent cleanup")
    for idx, link in enumerate(links, 1):
        add_limits(directory, idx)
        link.pop("remaining_bytes")
        link["quota"] = dict(sim=idx, outlet=idx, group=idx)
        lab_counters(directory, op="sample", **link["quota"], generation=1, bits=32, at=100, up=70, down=10)
    request["quota_at"] = 101
    rule.update(primary=[0], fallback=[])
    assert invoke(dict(plan, op="apply", confirm=invoke(plan)))["slot"] == 0
    senders[2].sendto(query, resolver)
    assert dns[2].recvfrom(128)[0] == query
    old = invoke(plan)
    lab_counters(directory, op="sample", **links[0]["quota"], generation=1, bits=32, at=101, up=90, down=10)
    stale = subprocess.run(route, input=json.dumps(dict(plan, op="apply", confirm=old)).encode(), capture_output=True)
    assert stale.returncode and b"observation changed" in stale.stderr
    assert invoke(dict(plan, op="apply", confirm=invoke(plan)))["decision"] == "deny"
    senders[2].sendto(query, resolver)
    assert not select(dns, [], [], 0.2)[0]
    rule["fallback"] = [1]
    assert invoke(dict(plan, op="apply", confirm=invoke(plan)))["slot"] == 1
    senders[2].sendto(query, resolver)
    assert dns[0].recvfrom(128)[0] == query
    assert invoke(dict(clean, op="apply", confirm=invoke(clean)))["cleared"]
    print("PASS ledger warning, stale quota, hard stop and explicit fallback")
    # The lab reads simulated USB counters in a private mount namespace.
    os.unshare(os.CLONE_NEWNS)
    subprocess.run(["mount", "--make-rprivate", "/"], check=True)
    devices = Path(directory) / "counters"
    lines = []
    for i, name in enumerate(plan["interfaces"], 11):
        net = devices / name
        (net / "device").mkdir(parents=True)
        (net / "statistics").mkdir()
        for filename, value in {"device/idVendor":1, "device/idProduct":1, "device/devnum":i,
                                "ifindex":socket.if_nametoindex(name), "statistics/tx_bytes":10,
                                "statistics/rx_bytes":5}.items():
            (net / filename).write_text(str(value))
        add_limits(directory, i)
        links[i-11]["quota"] = dict(sim=i, outlet=i, group=i)
        lines.append(dict(interface=name, **links[i-11]["quota"]))
    subprocess.run(["mount", "--bind", devices, "/sys/class/net"], check=True)
    request["quota_at"] = lab_counters(directory, op="collect_batch", lines=lines)["at"]
    rule["fallback"] = []
    confirmed = dict(plan, op="apply", confirm=invoke(plan))
    command = [lab, "--state-dir", directory, "watch-route", "--seconds", "1"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as watcher:
        try:
            watcher.stdin.write(json.dumps(confirmed).encode())
            watcher.stdin.close()
            for outcome in ("select", "deny"):
                assert select([watcher.stdout], [], [], 6)[0]
                sample = json.loads(watcher.stdout.readline())
                assert sample["decision"]["decision"] == outcome
                senders[2].sendto(query, resolver)
                if outcome == "select":
                    assert dns[2].recvfrom(128)[0] == query
                    (devices / "wan2/statistics/tx_bytes").write_text("110")
                else:
                    assert not select(dns, [], [], 0.2)[0]
        finally:
            watcher.terminate()
            watcher.wait(timeout=5)
    # Stopping the observer must not reopen the denied route.
    senders[2].sendto(query, resolver)
    assert not select(dns, [], [], 0.2)[0]
    outlet = lines[0]["outlet"]
    ledger = Path(directory) / "quota.json"
    before = ledger.read_bytes()
    stale = subprocess.run(command, input=json.dumps(confirmed).encode(), capture_output=True, timeout=6)
    assert stale.returncode and not stale.stdout and ledger.read_bytes() == before, stale
    request["quota_at"] = sample["samples"]["at"]
    fresh = dict(plan, op="apply", confirm=invoke(plan))
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as restarted:
        try:
            restarted.stdin.write(json.dumps(fresh).encode())
            restarted.stdin.close()
            assert select([restarted.stdout], [], [], 6)[0]
            sample = json.loads(restarted.stdout.readline())
            assert sample["decision"]["decision"] == "deny", sample
            before = ledger.read_bytes()
            competing = subprocess.run(command, input=json.dumps(fresh).encode(), capture_output=True, timeout=5)
            assert competing.returncode and b"route watcher already active" in competing.stderr
            assert not competing.stdout and ledger.read_bytes() == before
            (devices / lines[-1]["interface"] / "device/devnum").write_text("99")
            assert restarted.wait(timeout=6) != 0
            assert b"device generation changed" in restarted.stderr.read()
            assert ledger.read_bytes() == before
            senders[2].sendto(query, resolver)
            assert not select(dns, [], [], 0.2)[0]
        finally:
            if restarted.poll() is None:
                restarted.terminate()
                restarted.wait(timeout=5)
    print("PASS stale restart rejected, fresh restart denied, replug stopped before ledger commit")
    assert invoke(dict(clean, op="apply", confirm=invoke(clean)))["cleared"]
    report = quota(directory, "show", "outlet", str(outlet), "--at", str(sample["samples"]["at"]))
    assert report["action"] == "exclude_new_flows"
    print("PASS loimi quota add/show: hard limit survives observer exit and lab route cleanup")
    subprocess.run(["umount", "/sys/class/net"], check=True)
    print("PASS periodic quota enforcement using simulated USB counters")


def test_links():
    print(f"WAN lab routing: {lab} (example only). Product quota add/show: {binary}", flush=True)
    with ExitStack() as stack:
        directory = stack.enter_context(tempfile.TemporaryDirectory())
        clients, gateways, client_namespaces = [], [], []
        for _ in range(3):
            peer = namespace(stack)
            client_namespaces.append(namespace(stack))
            ip("link", "add", "wan", "type", "veth", "peer", "name", "gw")
            ip("link", "set", "gw", "netns", f"/proc/{os.getpid()}/fd/{peer}")
            clients.append(endpoint(stack, "wan", CLIENT))
            os.setns(peer, os.CLONE_NEWNET)
            gateways.append(endpoint(stack, "gw", GATEWAY))

        for phase, failed in enumerate([None, 0, None, 1, None, 2, None]):
            if phase:
                target = failed if failed is not None else phase // 2 - 1
                os.setns(client_namespaces[target], os.CLONE_NEWNET)
                ip("link", "set", "wan", "up" if failed is None else "down")

            messages = [bytes([phase, i]) for i in range(3)]
            for i, client in enumerate(clients):
                try:
                    client.sendto(messages[i], GATEWAY)
                except OSError as error:
                    if i != failed or error.errno != errno.ENETUNREACH:
                        raise
                else:
                    if i == failed:
                        raise AssertionError("disconnected client still has a route")
            for i, gateway in enumerate(gateways):
                if i == failed:
                    continue
                if gateway.recvfrom(64) != (messages[i], CLIENT):
                    raise AssertionError(f"unexpected request on link {i}")
                gateway.sendto(b"reply" + messages[i], CLIENT)
                if clients[i].recvfrom(64) != (b"reply" + messages[i], GATEWAY):
                    raise AssertionError(f"unexpected reply on link {i}")
            if phase < 6:
                exercise_policy(directory, clients, gateways, phase, failed)
            if select(clients + gateways, [], [], 0.2)[0]:
                raise AssertionError("unexpected packet after expected exchanges")
            print(f"PASS phase={phase} disconnected={failed}")
        forwarded(stack, directory)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        os.execvp("unshare", ["unshare", "-Urnpf", "--mount-proc", sys.executable, __file__, "--init"])
    if sys.argv[1:] == ["--init"] and os.getpid() == 1:
        sys.exit(subprocess.call([sys.executable, __file__, "--child"]))
    if sys.argv[1:] != ["--child"] or os.getuid() != 0:
        sys.exit("Run without arguments as an ordinary Linux user")
    test_links()
