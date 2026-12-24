#!/usr/bin/env python3
"""Wait until a plain HTTP fixture endpoint answers (bounded attempt budget).

Used by the client role to wait for the upstream HTTP fixture on its plain
8080 service. The gateway management API is TLS-only (non-loopback listen
requires `management.tls`), so management readiness uses `wait_https.py`
instead; never point this helper at port 8443.

Exits 0 on the first HTTP status line; any connection failure returns nonzero
so the caller's `until` loop retries.
"""
import socket
import sys
import time


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: wait_http.py HOST:PORT PATH", file=sys.stderr)
        return 2
    hostport, path = sys.argv[1], sys.argv[2]
    host, _, port = hostport.partition(":")
    if port == "8443":
        print("wait_http.py is plain HTTP only; management TLS is TLS-only",
              file=sys.stderr)
        return 2
    deadline = time.monotonic() + 5.0
    while True:
        try:
            with socket.create_connection((host, int(port)), timeout=1.0) as conn:
                conn.settimeout(1.0)
                conn.sendall(
                    f"GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n".encode()
                )
                data = conn.recv(1024)
            if data.startswith(b"HTTP/"):
                return 0
        except OSError:
            pass
        if time.monotonic() >= deadline:
            return 1
        time.sleep(0.1)


if __name__ == "__main__":
    sys.exit(main())
