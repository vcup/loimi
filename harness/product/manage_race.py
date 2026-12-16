#!/usr/bin/env python3
"""Serialize two subscription writers, then revoke permission while a writer waits."""
import manage_subscriptions as base
import wan_smoke as wan

CONFIG = base.CONFIG.replace("proxy {", "proxy {\n    manage-subscriptions #true")
INIT = base.INIT.replace('python3 /probe.py "$mode"', 'LOIMI_PID=$pid python3 /probe.py "$mode"').replace("for mode in denied enabled;", "for mode in enabled;")
PROBE = base.PROBE.split('if sys.argv[1] == "denied"')[0] + r"""
import fcntl, os
from concurrent.futures import ThreadPoolExecutor

def put(name, version):
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=6)
    payload = {"name":name, "expected_revision":version, "fragment":fragment.replace('"feed"', json.dumps(name))}
    conn.request("POST", "/api/v1/proxy/subscriptions/put", json.dumps(payload),
                 {"Authorization":"Bearer " + TOKEN, "Content-Type":"application/json"})
    reply = conn.getresponse()
    raw = reply.read()
    conn.close()
    assert TOKEN.encode() not in raw and b"private-test-url" not in raw
    return reply.status, json.loads(raw)

directory = os.open("/", os.O_DIRECTORY)
def queued(pool, names, revision):
    fcntl.flock(directory, fcntl.LOCK_EX)
    def handles():
        count = 0
        for fd in Path("/proc", os.environ["LOIMI_PID"], "fd").iterdir():
            try:
                count += fd.samefile("/")
            except FileNotFoundError:
                pass
        return count
    baseline = handles()
    jobs = [pool.submit(put, name, revision) for name in names]
    deadline = time.monotonic() + 3
    while handles() < baseline + len(names):
        assert time.monotonic() < deadline, [job.done() for job in jobs]
        time.sleep(.02)
    runtime(1, [])
    return jobs

with ThreadPoolExecutor(max_workers=2) as pool:
    initial = call("subscriptions")
    original = config.read_bytes()
    fcntl.flock(directory, fcntl.LOCK_EX)
    try:
        assert put("blocked", initial["revision"])[0] == 503
    finally:
        fcntl.flock(directory, fcntl.LOCK_UN)
    assert config.read_bytes() == original and call("subscriptions") == initial
    print("LOCK_TIMEOUT_OK", flush=True)
    names = ["alpha", "beta"]
    jobs = queued(pool, names, initial["revision"])
    fcntl.flock(directory, fcntl.LOCK_UN)
    results = [job.result() for job in jobs]
    codes = [code for code, _ in results]
    assert sorted(codes) == [200, 409], codes
    winner = codes.index(200)
    saved = call("subscriptions")
    assert saved == results[winner][1] and saved["subscriptions"] == [names[winner]]
    print("RACE_CAS_OK", flush=True)
    for revoke in (False, True):
        job, = queued(pool, ["third"], saved["revision"])
        text = config.read_text()
        replacement = text.replace("manage-subscriptions #true", "manage-subscriptions #false") if revoke else text + "\n// external\n"
        assert replacement != text
        config.write_text(replacement)
        fcntl.flock(directory, fcntl.LOCK_UN)
        assert job.result()[0] == (403 if revoke else 409)
        assert config.read_text() == replacement
        if not revoke:
            saved = call("subscriptions")
    runtime(1, [])
    assert not Path("/tmp/downloaded").exists()
    print("EXTERNAL_EDIT_REVOKE_OK", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, base.PEER, PROBE)
    expected = {"LOCK_TIMEOUT_OK", "RACE_CAS_OK", "EXTERNAL_EDIT_REVOKE_OK", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-25:]))
    print(*(line for line in lines if line in expected))
