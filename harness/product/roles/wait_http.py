#!/usr/bin/env python3
"""Wait until an HTTP endpoint answers 200 (with a bounded attempt budget).

Used by the gateway role to wait for loimi's local /healthz without a retry
loop in shell. Exits 0 on the first 2xx/3xx/4xx/5xx HTTP response; any
connection failure returns nonzero so the caller's `until` loop retries.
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
