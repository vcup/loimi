#!/usr/bin/env python3
"""KVM: local saves while subscription requests are in flight."""
import manage_subscriptions as management
import wan_smoke as wan

CONFIG = management.CONFIG.replace("proxy {", "proxy {\n    manage-subscriptions #true")
INIT = management.INIT.replace("denied enabled", "enabled")

# Share the authenticated guest client and startup checks only.
PROBE = management.PROBE.split('if sys.argv[1] == "denied":')[0] + r"""
current = edit("put", call("subscriptions")["revision"])
assert current["subscriptions"] == ["feed"]
for action in ("put", "delete"):
    payload = {"name": "feed", "expected_revision": current["revision"]}
    if action == "put":
        payload["fragment"] = fragment.replace("3600", "7200")
    body = json.dumps(payload).encode()
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)
    conn.putrequest("POST", "/api/v1/proxy/subscriptions/" + action)
    conn.putheader("Authorization", "Bearer " + TOKEN)
    conn.putheader("Content-Type", "application/json")
    conn.putheader("Content-Length", str(len(body)))
    conn.endheaders(body[:-1])

    # First save changes only a local comment, second also edits the feed.
    local = ("// local save during " + action + "\n").encode() + config.read_bytes()
    if action == "delete":
        assert b"3600" in local
        local = local.replace(b"interval-secs 3600", b"interval-secs 5400")
        assert b"interval-secs 5400" in local
    staging = config.with_suffix(".new")
    staging.write_bytes(local)
    staging.replace(config)
    conn.send(body[-1:])
    response = conn.getresponse()
    response.read()
    conn.close()
    assert config.read_bytes() == local, (action, "external edit overwritten", response.status)
    assert response.status == 409, (action, response.status)
    updated = call("subscriptions")
    assert updated["revision"] != current["revision"] and updated["subscriptions"] == ["feed"]
    current = updated
    print("LOCAL_SAVE_409", action, flush=True)

assert edit("delete", current["revision"])["subscriptions"] == []
saved = config.read_bytes()
assert saved.startswith(b"// local save during delete\n// local save during put\n")
assert TOKEN.encode() in saved and b"private-test-url" not in saved
runtime(1, [])
assert not Path("/tmp/downloaded").exists()
print("FRESH_DELETE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, management.PEER, PROBE)
    required = {"LOCAL_SAVE_409 put", "LOCAL_SAVE_409 delete", "FRESH_DELETE_OK", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
