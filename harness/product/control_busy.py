#!/usr/bin/env python3
"""Isolated guest: keep a transparent TCP stream live while a control write waits."""
import cache_busy
import cache_failure
import wan_smoke as wan

CONFIG = cache_failure.CONFIG.replace("interval-secs 1;", 'interval-secs 3600; policy "group:pick";')
PEER = cache_busy.PEER.split("            count =")[0] + r"""
            body = b"proxies: [{name: node, type: http, server: 192.0.2.1, port: 3128}]\nproxy-groups: [{name: pick, type: select, proxies: [node]}]\n"
            conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
"""
PROBE = cache_busy.PROBE.split("def blocked()")[0] + r"""
import threading
results = []
def control():
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=9)
    data = json.dumps(dict(subscription="feed",group="pick",member="node",expected_revision=revision)) if action == "groups/select" else None
    conn.request("POST", "/api/v1/proxy/" + action, data, {"Authorization":"Bearer " + TOKEN, "Content-Type":"application/json"})
    response = conn.getresponse()
    results.append(response.status)
    response.read()
    conn.close()

with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as client:
    os.setns(client.fileno())
    with dial(9090) as held:
        os.setns(gateway.fileno())
        held.settimeout(1)
        echo(held, b"before")
        revision = json.loads(get("/api/v1/proxy/groups", 200, True)[1])["groups"][0]["revision"]
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        fcntl.flock(fd, fcntl.LOCK_EX)
        try:
            worker = threading.Thread(target=control)
            worker.start()
            time.sleep(.25)
            assert not results, results
            echo(held, b"during")
            get("/api/v1/proxy/status", 200, True)
        finally:
            os.close(fd)
            worker.join(10)
        assert results == [200], results
        echo(held, b"after")
print("CONTROL_LIVE", action, flush=True)
"""

if __name__ == "__main__":
    failed = False
    for action in ("reload", "groups/select"):
        lines = wan.run_vm(CONFIG, cache_failure.INIT, PEER, f"action = {action!r}\n" + PROBE)
        if {"CONTROL_LIVE " + action, "LOIMI_VM_RESULT=0"}.difference(lines):
            print(action, lines[-16:])
            failed = True
        else:
            print("CONTROL_LIVE", action)
    raise SystemExit(int(failed))
