#!/usr/bin/env python3
"""Exercise unknown CA and silent TLS peer failures in offline KVM."""
import dns_tls as dot

INIT = dot.INIT.replace("wan wrong", "unknown stall").replace(
    "    loimi serve", '    echo "$mode" > /mode\n    loimi serve'
)

TIMER = r"""
import time
started = time.monotonic()

def budget():
    elapsed = time.monotonic() - started
    print("BUDGET", sys.argv[1:], elapsed, flush=True)
    if sys.argv[1] == "stall":
        assert 1.8 <= elapsed < 3, elapsed
    else:
        assert elapsed < 2, elapsed
"""
CLIENT = TIMER + dot.CLIENT.replace("    sys.exit(0)", "    budget()\n    sys.exit(0)") + "\nbudget()\n"

SERVER = dot.SERVER.split("Path(\"/ready")[0] + r"""
import time
Path("/unknown.kdl").write_text(config.replace("/ca.der", "/other.der"))
Path("/stall.kdl").write_text(config)
Path("/ready").touch()
rejected = stalled = 0
while True:
    ready, _, _ = select.select([tls, *plain], [], [], 0.2)
    if not ready:
        if Path("/done").exists():
            break
        continue
    assert ready == [tls], ("plaintext fallback", ready)
    conn, peer = tls.accept()
    with conn:
        assert peer[0] == "192.0.2.2"
        conn.settimeout(5)
        assert conn.recv(1, socket.MSG_PEEK) == b"\x16"
        if Path("/mode").read_text().strip() == "stall":
            start = time.monotonic()
            with conn.makefile("rb") as reader:
                record = reader.read(5)
                hello = reader.read(int.from_bytes(record[3:], "big"))
                assert hello.startswith(b"\x01") and b"dns.test" in hello
                assert not reader.read(1)
            elapsed = time.monotonic() - start
            print("STALL", elapsed, flush=True)
            assert 1.8 <= elapsed < 3, elapsed
            stalled += 1
            continue
        names.clear()
        try:
            context.wrap_socket(conn, server_side=True)
        except ssl.SSLError as exc:
            print("REJECT", names, exc.reason, flush=True)
            assert set(names) == {"dns.test"} and "ALERT" in exc.reason
            rejected += 1
        else:
            raise AssertionError("untrusted certificate accepted")
assert rejected == stalled == 2, (rejected, stalled)
print("DOT_FAILURES_OK", rejected, stalled, "plaintext 0")
"""


def peer_script():
    def credentials():
        return dot.peer_script().removesuffix(dot.SERVER)

    return (credentials() + 'Path("/ca.der").rename("/other.der")\n' + credentials()
            + 'assert Path("/ca.der").read_bytes() != Path("/other.der").read_bytes()\n' + SERVER)


if __name__ == "__main__":
    lines = dot.wan.run_vm(dot.CONFIG, INIT, peer_script(), CLIENT)
    if "LOIMI_VM_RESULT=0" not in lines or not any(line.startswith("DOT_FAILURES_OK") for line in lines):
        raise SystemExit("\n".join(lines[-50:]))
    for line in lines:
        if line.startswith(("LAN ", "MANAGEMENT ", "REJECT ", "STALL ", "BUDGET ", "DOT_FAILURES_OK")):
            print(line)
