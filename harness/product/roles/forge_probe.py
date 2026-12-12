#!/usr/bin/env python3
"""Upstream-side source-forgery injector (harness fixture).

The audit's `P0-A` claim is "a datagram whose source address claims to be a LAN
host is **not** forwarded when it arrives on the gateway's WAN ingress". Proving
that needs a sender willing to put a source address in the IP header that does
not belong to it, which is exactly what `IP_HDRINCL` on a raw socket does.

This module is the sender half. It runs on the upstream fixture (the only guest
on the management plane besides the gateway), listens on TCP 8081, and for each
`POST /forge` request emits a fixed script of raw datagrams at the client's LAN
address:

  * `FORGED` datagrams carry a **LAN** source (`LOIMI_SOURCE_VALIDATION_FORGED`,
    or the client's own lease). The gateway's reverse-path check for such a
    source leaves through `eth1` while the datagram arrives on `eth0`, so strict
    `rp_filter` must drop it before it can be forwarded;
  * `CONTROL` datagrams carry a **real** management-plane source and are the
    proof that "nothing arrived" is about the source, not about a broken path,
    a mis-bound socket or a fixture that sent nothing at all.

Both are sent to the same destination and UDP port, so the only difference
between a delivered control and a dropped forgery is the source address.

Why a request/response socket instead of "just send at boot": the client only
learns whether a datagram arrived by listening, and it must be listening before
the fixture sends. The client therefore opens its socket, *then* asks, and the
fixture answers with what it actually sent — a count, an interface and the
route it used — so the client's evidence can quote the sender's own account
rather than assuming the send happened.

Egress shape (measured, see the multi-VM report): a raw send needs a next hop to
resolve L2 against. With no route to the destination the kernel ARPs for it on
the management plane, never gets an answer, and the packet is silently never
transmitted — `sendto` still returns success. The scene therefore bakes an
injection route for the **single target host** (`LOIMI_FORGE_PREFIX`/
`LOIMI_FORGE_NEXTHOP`), installed under both profiles, and `upstream.sh` refuses
to start without it. A prefix route is deliberately not used: under the escape
hatch it would also fix the reply path and could mask a broken masquerade.

Stdlib only; single-threaded, one request per connection, no keep-alive.
"""
import json
import os
import socket
import struct
import sys

LISTEN = "0.0.0.0"
PORT = 8081

FORGED_SOURCE = os.environ["LOIMI_SOURCE_VALIDATION_FORGED"]
FORGED_COUNT = int(os.environ["LOIMI_SOURCE_VALIDATION_FORGED_COUNT"])
CONTROL_COUNT = int(os.environ["LOIMI_SOURCE_VALIDATION_CONTROL_COUNT"])
CONTROL_SOURCE = os.environ["LOIMI_SOURCE_VALIDATION_CONTROL"]
CLIENT_LAN = os.environ["LOIMI_CLIENT_LAN"]
TARGET_PORT = int(os.environ["LOIMI_SOURCE_VALIDATION_PORT"])
INGRESS = os.environ["LOIMI_SOURCE_VALIDATION_INGRESS"]
FORGE_PREFIX = os.environ.get("LOIMI_FORGE_PREFIX", "")
FORGE_NEXTHOP = os.environ.get("LOIMI_FORGE_NEXTHOP", "")


def checksum(data: bytes) -> int:
    if len(data) % 2:
        data += b"\x00"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


def raw_datagram(source: str, destination: str, port: int, payload: str,
                 identification: int) -> bytes:
    """One IPv4/UDP datagram with a caller-chosen source address."""
    body = payload.encode()
    udp = struct.pack("!HHHH", 40000, port, 8 + len(body), 0) + body
    header = struct.pack(
        "!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), identification, 0, 64,
        socket.IPPROTO_UDP, 0,
        socket.inet_aton(source), socket.inet_aton(destination))
    header = header[:10] + struct.pack("!H", checksum(header)) + header[12:]
    return header + udp


def send_one(source: str, destination: str, port: int, payload: str,
             identification: int) -> dict:
    """Send one datagram; report what the kernel accepted, not what was intended."""
    packet = raw_datagram(source, destination, port, payload, identification)
    sock = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
    try:
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_HDRINCL, 1)
        # Bind the device: the guest must not be able to "succeed" by emitting
        # the forgery on some other NIC, and the send has to leave through the
        # interface whose L2 the next hop is on.
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE,
                        (INGRESS + "\0").encode())
        try:
            sock.sendto(packet, (destination, 0))
        except OSError as error:
            return {"source": source, "sent": False, "error": str(error)}
    finally:
        sock.close()
    return {"source": source, "sent": True, "error": None}


def script() -> list:
    """The fixed send script: forgeries first, then controls.

    Ordering is the evidence: the client's socket sees the whole sequence, so a
    delivered control *after* the forgeries shows the path was still working
    while the forgeries were being dropped. Sending the controls last is not
    sufficient on its own (a path could die in between), which is why the client
    also re-checks the ordinary HTTP path in the same window.
    """
    entries = []
    # Both forged sources get the same number of attempts, so neither can be
    # under-sent and then read as "dropped": the counts come from the baked
    # environment, and the client holds the same numbers.
    for kind, source in (("FORGED", FORGED_SOURCE), ("FORGED_LIVE", CLIENT_LAN)):
        for index in range(1, FORGED_COUNT + 1):
            entries.append({"kind": kind, "source": source,
                            "payload": f"{kind}:{source}:{index}"})
    for index in range(1, CONTROL_COUNT + 1):
        entries.append({"kind": "CONTROL", "source": CONTROL_SOURCE,
                        "payload": f"CONTROL:{CONTROL_SOURCE}:{index}"})
    return entries


def run_script(destination: str, port: int) -> dict:
    results = []
    for identification, entry in enumerate(script(), start=1):
        outcome = send_one(entry["source"], destination, port, entry["payload"],
                           identification)
        results.append({**entry, **outcome})
    return {
        "destination": destination,
        "port": port,
        "ingress": INGRESS,
        "route_prefix": FORGE_PREFIX,
        "route_nexthop": FORGE_NEXTHOP,
        "sends": results,
        "forged_sent": sum(1 for item in results
                           if item["sent"] and item["kind"] != "CONTROL"),
        "control_sent": sum(1 for item in results
                            if item["sent"] and item["kind"] == "CONTROL"),
    }


def build_response(status: str, document: dict) -> bytes:
    payload = json.dumps(document).encode()
    return (
        f"HTTP/1.1 {status}\r\n"
        "Content-Type: application/json\r\n"
        f"Content-Length: {len(payload)}\r\n"
        "Connection: close\r\n"
        "\r\n"
    ).encode() + payload


def handle(conn: socket.socket) -> None:
    try:
        data = conn.recv(4096)
    except OSError:
        return
    if not data:
        return
    try:
        head = data.split(b"\r\n\r\n", 1)[0].decode("latin-1", "replace")
    except (IndexError, ValueError):
        return
    parts = head.split("\r\n")[0].split(" ")
    if len(parts) < 2:
        return
    method, path = parts[0], parts[1]
    if method == "POST" and path == "/forge":
        # The destination is the client's lease, not something the caller names:
        # the probe is about *this* scene's LAN client receiving a forged datagram.
        document = {"service": "forge-probe", "path": "/forge",
                    "ok": True, **run_script(CLIENT_LAN, TARGET_PORT)}
        response = build_response("200 OK", document)
    elif method == "GET" and path == "/forge":
        document = {"service": "forge-probe", "path": "/forge", "ok": True,
                    "ingress": INGRESS, "forged": FORGED_SOURCE,
                    "control": CONTROL_SOURCE, "target": CLIENT_LAN,
                    "port": TARGET_PORT,
                    "plan": script()}
        response = build_response("200 OK", document)
    else:
        response = build_response("404 Not Found",
                                  {"error": "not found", "path": path})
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
    if not FORGE_PREFIX or not FORGE_NEXTHOP:
        print("forge_probe: FAIL missing injection route in the baked environment",
              flush=True)
        return 1
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind((LISTEN, PORT))
    server.listen(8)
    print(f"forge_probe: listening on tcp/{PORT} (spoof={FORGED_SOURCE} "
          f"control={CONTROL_SOURCE} target={CLIENT_LAN} ingress={INGRESS})",
          flush=True)
    while True:
        try:
            conn, _peer = server.accept()
        except OSError:
            continue
        try:
            handle(conn)
        except Exception as error:  # a fixture must not die on one bad request
            print(f"forge_probe: request failed: {error}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
