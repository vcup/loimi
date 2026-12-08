#!/usr/bin/env python3
"""Synthetic authoritative DNS server for the upstream role.

Answers A/AAAA for `loimi.test` with a fixed record (and NXDOMAIN for anything
else) over UDP 53. A single-response UDP service is enough for the gateway's
hickory resolver and the scene's evidence; TCP is intentionally out of scope
and flagged in the research doc.
"""
import socket
import struct
import sys

LISTEN = "0.0.0.0"
PORT = 53
ZONE = "loimi.test"
ANSWER_A = "10.13.0.200"
ANSWER_AAAA = None  # this scene is IPv4-only; AAAA gets NODATA

TYPE_A = 1
TYPE_AAAA = 28
CLASS_IN = 1


def encode_name(name: str) -> bytes:
    return b"".join(bytes([len(label)]) + label.encode() for label in name.split(".")) + b"\x00"


def decode_name(packet: bytes, offset: int) -> tuple[str, int]:
    labels = []
    while True:
        length = packet[offset]
        if length & 0xC0 == 0xC0:
            # compression pointer; this scene's queries are uncompressed, but parse safely
            if offset + 1 >= len(packet):
                raise ValueError("truncated pointer")
            pointer = ((length & 0x3F) << 8) | packet[offset + 1]
            target, _ = decode_name(packet, pointer)
            labels.append(target)
            return ".".join(labels), offset + 2
        if length == 0:
            return ".".join(labels), offset + 1
        offset += 1
        labels.append(packet[offset:offset + length].decode("ascii", "replace"))
        offset += length


def header(txid: bytes, flags: int, qdcount: int = 0, ancount: int = 0,
           nscount: int = 0, arcount: int = 0) -> bytes:
    """A correct 12-byte DNS header."""
    return (txid + struct.pack("!HHHHH", flags, qdcount, ancount, nscount, arcount))


def build_response(query: bytes) -> bytes:
    if len(query) < 12:
        return b""
    txid = query[0:2]
    # parse question
    try:
        name, offset = decode_name(query, 12)
        qtype, qclass = struct.unpack("!HH", query[offset:offset + 4])
        question_end = offset + 4
    except (ValueError, struct.error):
        return header(txid, 0x8182)  # SERVFAIL

    if qclass != CLASS_IN:
        return header(txid, 0x8184)  # NOTIMP

    question = query[12:question_end]

    if name.lower() != ZONE:
        return header(txid, 0x8183, qdcount=1) + question  # NXDOMAIN

    if qtype == TYPE_A:
        answer = (
            b"\xc0\x0c"
            + struct.pack("!HHIH", TYPE_A, CLASS_IN, 60, 4)
            + socket.inet_aton(ANSWER_A)
        )
        return header(txid, 0x8180, qdcount=1, ancount=1) + question + answer
    # NODATA for AAAA (and any other qtype)
    return header(txid, 0x8180, qdcount=1) + question


def main() -> int:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((LISTEN, PORT))
    print("dns_server: listening on udp/53", flush=True)
    while True:
        try:
            query, peer = sock.recvfrom(512)
        except OSError:
            continue
        response = build_response(query)
        if response:
            sock.sendto(response, peer)


if __name__ == "__main__":
    sys.exit(main())
