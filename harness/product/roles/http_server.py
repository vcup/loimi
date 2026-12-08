#!/usr/bin/env python3
"""Synthetic HTTP fixture for the upstream role.

Serves `GET /hello` with a fixed JSON body over TCP 8080, and returns 404 for
other paths. This is the "upstream service" the client reaches through the
gateway's shared virtual network (direct L3, not HTTP-proxied by loimi in v0.1).
"""
import json
import socket
import sys

LISTEN = "0.0.0.0"
PORT = 8080


def handle(conn: socket.socket) -> None:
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
    if method == "GET" and path == "/hello":
        body = json.dumps({"service": "upstream-fixture", "path": "/hello", "ok": True})
        status = "200 OK"
    else:
        body = json.dumps({"error": "not found", "path": path})
        status = "404 Not Found"
    payload = body.encode()
    response = (
        f"HTTP/1.1 {status}\r\n"
        "Content-Type: application/json\r\n"
        f"Content-Length: {len(payload)}\r\n"
        "Connection: close\r\n"
        "\r\n"
    ).encode() + payload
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
    print("http_server: listening on tcp/8080", flush=True)
    while True:
        try:
            conn, _ = server.accept()
        except OSError:
            continue
        try:
            handle(conn)
        except Exception:
            pass


if __name__ == "__main__":
    sys.exit(main())
