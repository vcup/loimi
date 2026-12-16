#!/usr/bin/env python3
"""A reset after a partial upload must not replay the application prefix."""
import deny_fallback
import reload_proxy
import wan_smoke as wan

CONFIG = deny_fallback.CONFIG.replace("192.0.2.3", "192.0.2.1")
INIT = reload_proxy.INIT.replace("/peer.py &", "/peer.py &\nobserver=$!").replace(
    "python3 /probe.py",
    "ip netns exec client python3 /probe.py client\nwait $observer\npython3 /probe.py status",
)
PEER = r"""
import select, socket, struct
first = socket.create_server(("192.0.2.1", 3128))
backup = socket.create_server(("192.0.2.1", 3129))
origin = socket.create_server(("10.13.0.200", 9090))
watch = [first, backup, origin]
assert select.select(watch, [], [], 10)[0] == [first]
conn, addr = first.accept()
with conn, conn.makefile("rb") as stream:
    conn.settimeout(4)
    assert addr[0] == "192.0.2.2"
    if truncated:
        header = b"\x00" + bytes(range(16)) + bytes.fromhex("00 01 2382 01 0a0d00c8")
        assert stream.read(len(header)) == header
    else:
        assert stream.readline() == b"CONNECT 10.13.0.200:9090 HTTP/1.1\r\n"
        while stream.readline() not in (b"", b"\r\n"):
            pass
        conn.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
    assert stream.read(7) == b"partial"
    if half_close:
        assert stream.read(1) == b""
    if truncated:
        conn.sendall(b"\x00\x02x")  # One of the two declared addon bytes is missing.
        conn.shutdown(socket.SHUT_WR)
    else:
        conn.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
assert not select.select(watch, [], [], 1)[0]
print("NO_REPLAY", flush=True)
"""
PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import socket, sys
if sys.argv[1] == "client":
    with socket.create_connection(("10.13.0.200", 9090), timeout=5) as client:
        client.sendall(b"partial")
        if half_close:
            client.shutdown(socket.SHUT_WR)
        try:
            assert not client.recv(1)
        except ConnectionResetError:
            pass
else:
    status = json.loads(get("/api/v1/proxy/status", 200, True)[1])
    end = status["last_tcp_end"]
    # Only shutdown requests a flush; it does not imply remote application receipt.
    assert end["upload_bytes"] == 7 and end["flushed_upload_bytes"] == (7 if half_close else 0), end
    assert end["download_bytes"] == 0 and end["reason"] == ("unexpected_eof" if truncated else "reset"), end
    decision, = status["recent_decisions"]
    assert decision["attempts"] == 1 and decision["result"] == "connected"
    print("PARTIAL_RESET_OK", end, flush=True)
"""

if __name__ == "__main__":
    vless = CONFIG.replace('protocol "http";', 'protocol "vless"; tls #false; password "00010203-0405-0607-0809-0a0b0c0d0e0f";', 1)
    for half_close, truncated in ((False, False), (True, False), (True, True)):
        setup = f"half_close = {half_close!r}\ntruncated = {truncated!r}\n"
        lines = wan.run_vm(vless if truncated else CONFIG, INIT, setup + PEER, setup + PROBE)
        if (not {"NO_REPLAY", "LOIMI_VM_RESULT=0"}.issubset(lines)
                or not any(line.startswith("PARTIAL_RESET_OK") for line in lines)):
            raise SystemExit("\n".join(lines[-25:]))
        print("half_close", half_close, *(line for line in lines if line.startswith(("NO_REPLAY", "PARTIAL_RESET_OK"))))
