#!/usr/bin/env python3
"""Synthetic HTTP fixture for the upstream role.

Serves three paths over TCP 8080:

  GET /hello  -> fixed JSON body (the v0.1/v0.2 "upstream service" check)
  GET /peer   -> `{"peer": "<client ip>", ...}`: the source address this fixture
                 observed for *this* request
  anything else -> 404

`/peer` exists for the v0.3.0 NAT evidence. The client reaches this fixture from
its LAN address through the gateway, so a correct masquerade makes the observed
peer the gateway's management-plane address; the client compares that against
the peer it observes when it deliberately bypasses the gateway on the management
plane. The two values must differ, which is what makes "went through the NAT"
causal rather than assumed.

This remains a stdlib-only fixture: single-threaded, one request per connection,
no keep-alive. It is not a production HTTP stack and does not pretend to be.
"""
import json
import socket
import sys

LISTEN = "0.0.0.0"
PORT = 8080


def build_response(status: str, document: dict) -> bytes:
    payload = json.dumps(document).encode()
    return (
        f"HTTP/1.1 {status}\r\n"
        "Content-Type: application/json\r\n"
        f"Content-Length: {len(payload)}\r\n"
        "Connection: close\r\n"
        "\r\n"
    ).encode() + payload


def handle(conn: socket.socket, peer: tuple) -> None:
    try:
        data = conn.recv(4096)
    except OSError:
        return
    if not data:
        return
    request = data.decode("latin-1", "replace")
    lines = request.split("\r\n")
    if not lines or not lines[0]:
        return
    parts = lines[0].split(" ")
    if len(parts) < 2:
        return
    method, path = parts[0], parts[1]
    observed = peer[0]
    if method == "GET" and path == "/hello":
        response = build_response("200 OK", {
            "service": "upstream-fixture",
            "path": "/hello",
            "ok": True,
            "peer": observed,
        })
    elif method == "GET" and path == "/peer":
        response = build_response("200 OK", {
            "service": "upstream-fixture",
            "path": "/peer",
            "ok": True,
            "peer": observed,
        })
    else:
        response = build_response("404 Not Found", {
            "error": "not found",
            "path": path,
            "peer": observed,
        })
    try:
        conn.sendall(response)
    except OSError:
        pass
    finally:
        try:
            conn.close()
        except OSError:
            pass


def main() -> int:
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind((LISTEN, PORT))
    server.listen(16)
    print("http_server: listening on tcp/8080 (/hello, /peer)", flush=True)
    while True:
        try:
            conn, peer = server.accept()
        except OSError:
            continue
        try:
            handle(conn, peer)
        except Exception:
            pass


if __name__ == "__main__":
    sys.exit(main())
