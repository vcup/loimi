#!/usr/bin/env python3
"""Wait until the TLS-only management API answers `/healthz`.

The management listener is non-loopback in this scene (0.0.0.0:8443), and the
product refuses that without `management.tls`; remote management is TLS-only.
This helper therefore speaks HTTPS and verifies the certificate against the
baked fixture CA with the configured server name (SNI + hostname check). It
never falls back to plaintext.

Usage: wait_https.py HOST:PORT PATH CA_FILE SERVER_NAME
Exits 0 on the first HTTP status line, nonzero on a connection, certificate or
verification failure so the caller's `until` loop retries.
"""
import socket
import ssl
import sys
import time


def probe(host: str, port: int, path: str, ca_file: str, server_name: str) -> bool:
    context = ssl.create_default_context(cafile=ca_file)
    context.check_hostname = True
    context.verify_mode = ssl.CERT_REQUIRED
    try:
        with socket.create_connection((host, port), timeout=1.0) as raw:
            raw.settimeout(1.0)
            with context.wrap_socket(raw, server_hostname=server_name) as conn:
                conn.sendall(
                    f"GET {path} HTTP/1.1\r\nHost: {server_name}:{port}\r\n"
                    "Connection: close\r\n\r\n".encode()
                )
                return conn.recv(1024).startswith(b"HTTP/")
    except (OSError, ssl.SSLError):
        return False


def main() -> int:
    if len(sys.argv) != 5:
        print("usage: wait_https.py HOST:PORT PATH CA_FILE SERVER_NAME", file=sys.stderr)
        return 2
    hostport, path, ca_file, server_name = sys.argv[1:]
    host, _, port = hostport.partition(":")
    deadline = time.monotonic() + 5.0
    while True:
        if probe(host, int(port), path, ca_file, server_name):
            return 0
        if time.monotonic() >= deadline:
            return 1
        time.sleep(0.1)


if __name__ == "__main__":
    sys.exit(main())
