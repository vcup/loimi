#!/usr/bin/env python3
"""WAN sends FIN first. The LAN client may still upload after observing EOF."""
import late_stream as base
import wan_smoke as wan

PEER = base.PEER.split("        assert stream.read() == name.encode()")[0] + r"""
        assert stream.read(1) == b"?"
        conn.sendall(name.encode())
        conn.shutdown(socket.SHUT_WR)
        assert stream.read() == b"late:" + name.encode()
        print(name, "WAN_UPLOAD_OK", flush=True)
"""

PROBE = r"""
import socket, time
for name, port in [("HTTP", 9090), ("SOCKS5", 9091)]:
    with socket.create_connection(("10.13.0.200", port), timeout=7) as client:
        client.sendall(b"?")
        with client.makefile("rb") as stream:
            assert stream.read() == name.encode()
        print(name, "LAN_EOF", flush=True)
        time.sleep(.25)
        client.sendall(b"late:" + name.encode())
        client.shutdown(socket.SHUT_WR)
"""

if __name__ == "__main__":
    lines = wan.run_vm(base.CONFIG, base.INIT, PEER, PROBE)
    expected = [f"{name} {event}" for name in ("HTTP", "SOCKS5")
                for event in ("LAN_EOF", "WAN_UPLOAD_OK")]
    if [line for line in lines if line in expected] != expected or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-40:]))
    print(*expected, sep="\n")
