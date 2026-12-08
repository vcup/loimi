#!/usr/bin/env python3
"""Client-side cross-VM evidence checks.

Stdlib-only HTTP client. Reads the scene constants (gateway/upstream addresses,
token, fixture expectations) from environment variables baked by the initramfs
builder, so the same script works for any run. Every check prints a fixed
serial marker before its verdict and exits nonzero on the first failure.

Marker order matches the scene contract; each marker value is a Python bool
literal (True/False) so tests and the orchestrator can parse it unambiguously.

Exit code: 0 = all checks passed, 1 = a check failed.
"""
import json
import os
import socket
import sys

GATEWAY = os.environ["LOIMI_GATEWAY"]
UPSTREAM = os.environ["LOIMI_UPSTREAM"]
TOKEN = os.environ["LOIMI_TOKEN"]
MGMT_PORT = int(os.environ["LOIMI_MGMT_PORT"])
HTTP_PORT = int(os.environ["LOIMI_HTTP_PORT"])
ZONE = os.environ["LOIMI_ZONE"]
ANSWER = os.environ["LOIMI_ANSWER"]


def http(method: str, host: str, port: int, path: str, *, token: str | None, body: str | None = None):
    payload = (body or "").encode()
    headers = [
        f"{method} {path} HTTP/1.1",
        f"Host: {host}:{port}",
        "Connection: close",
    ]
    if token is not None:
        headers.append(f"Authorization: Bearer {token}")
    if method == "POST":
        headers.append("Content-Type: application/json")
        headers.append(f"Content-Length: {len(payload)}")
    request = "\r\n".join(headers) + "\r\n\r\n" + (body or "")
    with socket.create_connection((host, port), timeout=5.0) as conn:
        conn.settimeout(5.0)
        conn.sendall(request.encode())
        chunks = []
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    head, _, body_bytes = raw.partition(b"\r\n\r\n")
    status_line = head.split(b"\r\n", 1)[0].decode("latin-1")
    status = int(status_line.split(" ")[1])
    return status, body_bytes.decode("utf-8", "replace")


def check(name: str, condition: bool, detail: str = "") -> None:
    print(f"LOIMI_PRODUCT_{name}={condition}", flush=True)
    if not condition:
        print(f"LOIMI_PRODUCT_FAILURE={name}:{detail}", flush=True)
        sys.exit(1)


def main() -> int:
    # 1. upstream HTTP fixture is reachable directly from the client (shared L2).
    status, body = http("GET", UPSTREAM, HTTP_PORT, "/hello", token=None)
    check("HTTP_UPSTREAM", status == 200 and json.loads(body).get("ok") is True,
          f"status={status} body={body}")

    # 2. loimi management API healthz is unauthenticated.
    status, _ = http("GET", GATEWAY, MGMT_PORT, "/healthz", token=None)
    check("API_HEALTHZ", status == 200, f"status={status}")

    # 3. management API rejects requests without a Bearer token.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=None)
    check("API_STATUS_NOAUTH", status == 401, f"status={status}")

    # 4. authenticated status returns the service snapshot with the v0.1
    #    contract: schema_version, captured_at, source_revision, components.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=TOKEN)
    doc = json.loads(body)
    component_ids = {item.get("id") for item in doc.get("components", [])}
    check("API_STATUS",
          status == 200 and doc.get("schema_version") == 1
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-")
          and {"gateway", "network", "dns"} <= component_ids
          and doc.get("network", {}).get("interface_count", 0) > 0,
          f"status={status} body={body}")

    # 5. authenticated interface inventory includes gateway eth0 and lo, each
    #    carrying the v0.1 fields id/kind/mtu.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/network/interfaces", token=TOKEN)
    inventory = json.loads(body)
    by_name = {item.get("name"): item for item in inventory.get("interfaces", [])}
    eth0 = by_name.get("eth0", {})
    lo = by_name.get("lo", {})
    check("API_INTERFACES",
          status == 200 and bool(inventory.get("captured_at"))
          and inventory.get("source_revision", "").startswith("loimi-")
          and {"eth0", "lo"} <= set(by_name)
          and eth0.get("id") == "if-eth0" and isinstance(eth0.get("mtu"), int) and eth0.get("mtu", 0) > 0
          and lo.get("id") == "if-lo" and lo.get("kind") == "loopback",
          f"status={status} body={body}")

    # 6. DNS resolution through loimi (gateway forwards to the upstream fixture).
    status, body = http("POST", GATEWAY, MGMT_PORT, "/api/v1/dns/resolve",
                        token=TOKEN, body=json.dumps({"name": ZONE, "record_type": "A"}))
    doc = json.loads(body)
    answers = {answer.get("address") for answer in doc.get("answers", [])}
    check("API_RESOLVE",
          status == 200 and ANSWER in answers and doc.get("upstream") == f"{UPSTREAM}:53"
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-"),
          f"status={status} body={body}")

    print("LOIMI_PRODUCT_ALL_CHECKS_PASSED=True", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
