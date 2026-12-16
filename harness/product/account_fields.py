#!/usr/bin/env python3
"""Compare reported account fields with LAN admission and observed WAN CONNECTs."""
import account_proxy as admission
import wan_smoke as wan


HEADERS = {
    "unknown": "upload=3; download=7; total=0; expire=0",
    "missing": "",
    "partial": "upload=0; total=10",
    "unused": "upload=0; download=0; total=10; expire=0",
    "single": "upload=10; total=10",
    "overflow": "upload=18446744073709551614; download=2; total=18446744073709551615",
    "spent": "upload=3; download=7; total=10",
    "refill": "upload=3; download=7; total=20",
}

# Keep the existing publisher handshake and WAN observer, changing only the fixtures.
PEER = (admission.PEER.split("    headers =")[0]
        + f"    headers = {HEADERS!r}\n    previous = None"
        + admission.PEER.split("    previous = None")[1]).replace(
            '(b"unknown", b"refill", b"renewed")',
            '(b"unknown", b"missing", b"partial", b"unused", b"refill")',
        )
INIT = admission.INIT.replace("ip netns exec client python3 /probe.py", "python3 /probe.py").replace(
    "ACCOUNT_ADMISSION_OK", "ACCOUNT_FIELDS_OK"
)

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import os, socket, time

fields = ("upload_bytes", "download_bytes", "used_bytes", "total_bytes", "remaining_bytes",
          "expires_at", "expired", "account_blocked")
cases = {
    "unknown": (3, 7, 10, None, None, None, None, False),
    "missing": (None, None, None, None, None, None, None, False),
    "partial": (0, None, None, 10, None, None, None, False),
    "unused": (0, 0, 0, 10, 10, None, None, False),
    "single": (10, None, None, 10, 0, None, None, True),
    "overflow": (2**64-2, 2, None, 2**64-1, 0, None, None, True),
    "spent": (3, 7, 10, 10, 0, None, None, True),
    "refill": (3, 7, 10, 20, 10, None, None, False),
}

for phase, expected in cases.items():
    open("/tmp/set-" + phase, "w").close()
    deadline = time.monotonic() + 10
    while not os.path.exists("/tmp/received-" + phase):
        assert time.monotonic() < deadline, phase
        time.sleep(0.05)
    _, raw = get("/api/v1/proxy/status", 200, True)
    feed, = json.loads(raw)["subscriptions"]
    assert feed["name"] == "feed" and not feed["last_error"], phase
    actual = tuple(feed["account"][k] for k in fields[:-1]) + (feed["account_blocked"],)
    assert json.dumps(actual) == json.dumps(expected), (phase, fields, actual, expected)

    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as lan:
        os.setns(lan.fileno())
        try:
            with socket.create_connection(("10.13.0.200", 9090), timeout=5) as sock:
                try:
                    sock.sendall(phase.encode() + b"\n")
                    reply = sock.makefile("rb").read(2)
                except ConnectionResetError:
                    reply = b""
                assert reply == (b"" if expected[-1] else b"ok"), (phase, reply)
        finally:
            os.setns(gateway.fileno())
    print("ACCOUNT_FIELDS", phase, actual, reply, flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(admission.CONFIG, INIT, PEER, PROBE)
    if not {"ACCOUNT_FIELDS_OK", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line.startswith("ACCOUNT_FIELDS")))
