"""Byte-level HTTP relay for the browser scripts that put a proxy in front of a
real gateway.

The WebUI opens a long-lived SSE stream (`/api/v1/observability/stream`) and
the gateway answers with chunked framing. A proxy that buffers whole responses
would hang on that stream (and `http.client` raises `IncompleteRead` when the
connection is later cut). This relay forwards the request and then pumps the
upstream bytes to the browser as they arrive, preserving status, every
`Set-Cookie` header, the browser Host/Origin/Cookie/X-loimi-CSRF headers and
chunked framing exactly as the gateway sent them.
"""
from __future__ import annotations

import select
import socket

# Only connection-management headers are dropped; Host, Origin, Cookie and
# X-loimi-CSRF must reach the gateway unchanged (the CSRF check compares the
# Origin against the Host it receives).
HOP_BY_HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization",
              "te", "trailers", "transfer-encoding", "upgrade"}


def relay(handler, backend_port: int, on_status=None) -> None:
    """Forward one request to the backend and stream the response back."""
    length = int(handler.headers.get("Content-Length", 0) or 0)
    body = handler.rfile.read(length) if length else b""
    lines = [f"{handler.command} {handler.path} HTTP/1.1"]
    for key, value in handler.headers.items():
        if key.lower() in HOP_BY_HOP or key.lower() == "content-length":
            continue
        lines.append(f"{key}: {value}")
    if body:
        lines.append(f"Content-Length: {len(body)}")
    # The upstream closes after this response; the browser side is told the same
    # so neither HTTP/1.0 nor HTTP/1.1 clients wait for a keep-alive that ends.
    lines.append("Connection: close")
    request = ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body
    upstream = socket.create_connection(("127.0.0.1", backend_port), timeout=10)
    try:
        upstream.sendall(request)
        header = b""
        first = True
        while True:
            readable, _, _ = select.select([upstream, handler.connection], [], [], 30)
            if handler.connection in readable:
                # The browser went away (closed tab or EventSource disconnect).
                try:
                    if handler.connection.recv(1, socket.MSG_PEEK) == b"":
                        break
                except OSError:
                    break
            if upstream not in readable:
                continue
            data = upstream.recv(65536)
            if not data:
                break
            if first:
                header += data
                head, separator, rest = header.partition(b"\r\n\r\n")
                if not separator:
                    continue
                if on_status is not None:
                    on_status(head.split(b"\r\n", 1)[0])
                first = False
                handler.wfile.write(head + separator + rest)
            else:
                handler.wfile.write(data)
            handler.wfile.flush()
    finally:
        upstream.close()
