#!/usr/bin/env python3
"""KVM: a pending fake-IP reservation must not stall existing mappings or TCP."""
import fake_proxy as fixture
import wan_smoke as wan

PEER = fixture.PEER.split("with socket.socket() as tcp")[0].replace("bypass.test", "new.test") + r"""
def echo(conn, client):
    assert client[0] == "192.0.2.2", client
    with conn, conn.makefile("rb") as stream:
        for line in stream:
            conn.sendall(b"origin:" + line)

with socket.create_server((origin, 9090)) as server:
    server.settimeout(12)
    threading.Thread(target=answer, daemon=True).start()
    workers = []
    for _ in range(2):
        worker = threading.Thread(target=echo, args=server.accept())
        worker.start()
        workers.append(worker)
    for worker in workers:
        worker.join()
    print("FAKE_PEER_DONE", flush=True)
"""

PROBE = fixture.PROBE.split("fake = resolve")[0] + r"""
import fcntl, os, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

def blocked():
    return any("-> FLOCK" in row and any(word.endswith(":" + inode) for word in row.split())
               for row in Path("/proc/locks").read_text().splitlines())

def dial():
    return socket.create_connection((fake, 9090), timeout=1.5)

def echo(conn, label):
    conn.sendall(label + b"\n")
    with conn.makefile("rb") as stream:
        assert stream.readline() == b"origin:" + label + b"\n", label

def fresh():
    with dial() as conn:
        echo(conn, b"fresh")

fake = resolve("origin.test")
assert fake.startswith("198.18.0."), fake
directory = Path("/tmp/network.toml.fake-ip")
snapshot, = directory.glob("*.snapshot")
original = snapshot.read_bytes()
with dial() as held, ThreadPoolExecutor(max_workers=3) as workers:
    echo(held, b"before")
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    inode = str(os.fstat(fd).st_ino)
    fcntl.flock(fd, fcntl.LOCK_EX)
    try:
        pending = workers.submit(resolve, "new.test")
        deadline = time.monotonic() + 2
        while not blocked():
            assert time.monotonic() < deadline and not pending.done(), "no reservation waiter"
            time.sleep(.02)
        print("FAKE_WRITER_BLOCKED", flush=True)
        # Distinguish the allocation wait itself from a subsequent dial blocking
        # the forwarding task while it looks up an existing mapping.
        probes = {"held": workers.submit(echo, held, b"held")}
        probes["held"].exception(timeout=2)
        probes["fresh"] = workers.submit(fresh)
        time.sleep(.15)
        if probes["held"].exception() is None:
            probes["during_dial"] = workers.submit(echo, held, b"during_dial")
        failures = {}
        for name, probe in probes.items():
            error = probe.exception(timeout=4)
            if error is not None:
                failures[name] = repr(error)
            print("FAKE_ECHO", name, repr(error) if error else "ok", flush=True)
        assert blocked() and not pending.done() and snapshot.read_bytes() == original
    finally:
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)
    assigned = pending.result(timeout=5)
    assert assigned.startswith("198.18.0.") and assigned != fake, assigned
    assert snapshot.read_bytes() != original
    print("FAKE_PERSISTED", flush=True)
    assert not failures, failures
    echo(held, b"released")
"""

if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, fixture.INIT, PEER, PROBE)
    required = {"FAKE_WRITER_BLOCKED", "FAKE_ECHO held ok", "FAKE_ECHO fresh ok",
                "FAKE_ECHO during_dial ok", "FAKE_PERSISTED", "FAKE_PEER_DONE", "FAKE_CLEAN", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-32:]))
    print("\n".join(line for line in lines if line in required))
