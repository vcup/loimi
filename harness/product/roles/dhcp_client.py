#!/usr/bin/env python3
"""Minimal DHCPv4 client for the v0.3.0 product scene.

This is a **test client**, not a product component: the scene needs a real
DHCPv4 client running inside an addressless guest, and neither ISC dhclient nor
udhcpc exists in the direct-boot rootfs. It speaks the wire protocol the
gateway's `loimi-core::lan` responder implements and fails closed on anything
the server gets wrong.

Why it is hand-written rather than `ip`/netlink
-----------------------------------------------
A DHCP client must transmit before it holds an address. The obvious
implementation — bind `0.0.0.0:68`, `sendto("255.255.255.255", 67)` — fails in a
guest that also carries a management-plane address: with two interface-scoped
routes and no default route the kernel has no route for the limited broadcast
address and returns `ENETUNREACH`. Measured on the development host with
`10.13.0.2/24` on eth0 and an addressless eth1:

    sendto(255.255.255.255)                     -> OSError 101 Network is unreachable
    after `ip route add 255.255.255.255/32 eth1` -> sends
    sendmsg() with IP_PKTINFO naming eth1        -> sends

The gateway faces the mirror-image problem when it replies, and solves it with
the same host route (see `roles/gateway.sh`). This client instead names its
egress interface per datagram with `IP_PKTINFO`, so it does not need a route it
would otherwise have to leave behind in the guest.

Receiving is where the kernel is least obvious. Measured:

    socket not pinned to a device, bound 0.0.0.0:68      -> receives the broadcast
    socket with SO_BINDTODEVICE on an addressless iface  -> drops it (timeout)

so this client does **not** pin the device. It instead reads `IP_PKTINFO` from
`recvmsg` and reports which interface the reply actually arrived on, which is
the evidence that the reply came in over the LAN plane rather than eth0.

Protocol (RFC 2131 §4.3, the state machine a real client follows)
----------------------------------------------------------------
    DISCOVER (broadcast; 53=1, hostname, parameter request list)
    OFFER    <- server replies; 53=2, 54, 51
    REQUEST  (broadcast; 53=3, 50=offered address, 54=server identifier)
    ACK      <- 53=5, yiaddr == requested, same xid
    then options 1 (mask), 3 (router) and 6 (DNS) are installed in the guest.

A NAK (53=6) is a failure, never a silent retry. A missing option 3 or 6 is a
failure too: this scene exists to prove the client learns its router and
resolver from DHCP rather than from a static file.

Output: `LOIMI_DHCP_*` lines carry the wire facts to the serial log.
Exit code: 0 = lease obtained (and applied with `--apply`), 1 = any failure.
"""
import argparse
import os
import socket
import struct
import subprocess
import sys
import time

# BOOTP field offsets (RFC 951, RFC 2131 §2).
OFFSET_OP = 0
OFFSET_HTYPE = 1
OFFSET_HLEN = 2
OFFSET_XID = 4
OFFSET_FLAGS = 10
OFFSET_YIADDR = 16
OFFSET_CHADDR = 28
OFFSET_COOKIE = 236
FRAME_LEN = 240
COOKIE = b"\x63\x82\x53\x63"

BOOTREQUEST = 1
BOOTREPLY = 2
HTYPE_ETHERNET = 1
HLEN_ETHERNET = 6
FLAG_BROADCAST = 0x8000

OPTION_PAD = 0
OPTION_END = 255
OPTION_SUBNET_MASK = 1
OPTION_ROUTER = 3
OPTION_DNS = 6
OPTION_HOSTNAME = 12
OPTION_REQUESTED_ADDRESS = 50
OPTION_LEASE_TIME = 51
OPTION_MESSAGE_TYPE = 53
OPTION_SERVER_IDENTIFIER = 54
OPTION_PARAMETER_REQUEST = 55
OPTION_MESSAGE = 56

DISCOVER = 1
OFFER = 2
REQUEST = 3
ACK = 5
NAK = 6

IP_PKTINFO = 8
IN_PKTINFO = struct.Struct("i4s4s")
PARAMETER_LIST = bytes([OPTION_SUBNET_MASK, OPTION_ROUTER, OPTION_DNS, OPTION_LEASE_TIME])


class DhcpError(RuntimeError):
    """A named failure; main() reports the message on serial."""


def checksum(data: bytes) -> int:
    if len(data) % 2:
        data += b"\x00"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


def build_request(xid: int, mac: bytes, message_type: int, options: dict) -> bytes:
    """One BOOTREQUEST frame with a DHCP option area."""
    frame = bytearray(FRAME_LEN)
    frame[OFFSET_OP] = BOOTREQUEST
    frame[OFFSET_HTYPE] = HTYPE_ETHERNET
    frame[OFFSET_HLEN] = HLEN_ETHERNET
    struct.pack_into("!I", frame, OFFSET_XID, xid)
    # The client has no address yet, so RFC 2131 §4.1 asks it to set the
    # broadcast flag: an OFFER unicast to yiaddr cannot be delivered to a host
    # that has not installed that address yet (verified: such a reply is dropped).
    struct.pack_into("!H", frame, OFFSET_FLAGS, FLAG_BROADCAST)
    frame[OFFSET_CHADDR:OFFSET_CHADDR + 6] = mac
    frame[OFFSET_COOKIE:OFFSET_COOKIE + 4] = COOKIE
    frame.extend(bytes([OPTION_MESSAGE_TYPE, 1, message_type]))
    for code in sorted(options):
        value = options[code]
        if len(value) > 255:
            raise DhcpError(f"option {code} does not fit in one DHCP option")
        frame.extend(bytes([code, len(value)]))
        frame.extend(value)
    frame.append(OPTION_END)
    return bytes(frame)


def parse_reply(frame: bytes) -> dict:
    """Decode a BOOTP/DHCP reply; raises DhcpError on malformed input."""
    if len(frame) < FRAME_LEN:
        raise DhcpError(f"reply shorter than {FRAME_LEN} bytes: {len(frame)}")
    if frame[OFFSET_OP] != BOOTREPLY:
        raise DhcpError(f"reply op is {frame[OFFSET_OP]}, not BOOTREPLY")
    if frame[OFFSET_COOKIE:OFFSET_COOKIE + 4] != COOKIE:
        raise DhcpError("reply is missing the DHCP magic cookie")
    options: dict = {}
    offset = FRAME_LEN
    while offset < len(frame):
        code = frame[offset]
        if code == OPTION_PAD:
            offset += 1
            continue
        if code == OPTION_END:
            break
        if offset + 1 >= len(frame):
            raise DhcpError("truncated DHCP option")
        length = frame[offset + 1]
        end = offset + 2 + length
        if end > len(frame):
            raise DhcpError("DHCP option overruns the frame")
        options.setdefault(code, frame[offset + 2:end])
        offset = end
    message_type = options.get(OPTION_MESSAGE_TYPE)
    if not message_type or len(message_type) != 1:
        raise DhcpError("reply carries no usable DHCP message type")
    return {
        "xid": struct.unpack("!I", frame[OFFSET_XID:OFFSET_XID + 4])[0],
        "yiaddr": frame[OFFSET_YIADDR:OFFSET_YIADDR + 4],
        "options": options,
        "message_type": message_type[0],
    }


def dotted(value: bytes) -> str:
    return ".".join(str(octet) for octet in value)


def required_ipv4(options: dict, code: int, label: str) -> str:
    value = options.get(code)
    if value is None:
        raise DhcpError(f"reply carries no {label} (option {code})")
    if len(value) < 4:
        raise DhcpError(f"{label} (option {code}) is shorter than 4 bytes")
    return dotted(value[:4])


def interface_index(name: str) -> int:
    path = f"/sys/class/net/{name}/ifindex"
    try:
        with open(path, encoding="ascii") as stream:
            return int(stream.read().strip())
    except OSError as error:
        raise DhcpError(f"cannot read {path}: {error}") from error


def open_client():
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    sock.setsockopt(socket.IPPROTO_IP, IP_PKTINFO, 1)
    sock.bind(("0.0.0.0", 68))
    return sock


def send_broadcast(sock, index: int, payload: bytes) -> None:
    """sendmsg() naming the egress interface; fixes ENETUNREACH for 255.255.255.255."""
    control = IN_PKTINFO.pack(index, b"\x00" * 4, b"\x00" * 4)
    sock.sendmsg([payload], [(socket.IPPROTO_IP, IP_PKTINFO, control)], 0,
                 ("255.255.255.255", 67))


def recv_reporting_interface(sock, timeout: float):
    sock.settimeout(max(0.05, timeout))
    payload, ancillary, _flags, address = sock.recvmsg(2048, 1024)
    arrived_on = None
    for level, kind, data in ancillary:
        if level == socket.IPPROTO_IP and kind == IP_PKTINFO:
            arrived_on = IN_PKTINFO.unpack(data[:12])[0]
    return payload, address, arrived_on


def transact(sock, index: int, xid: int, frame: bytes, wanted: tuple, timeout: float) -> dict:
    """Send `frame` until a reply of the wanted type arrives; retries with backoff."""
    deadline = time.monotonic() + timeout
    delay = 0.3
    while time.monotonic() < deadline:
        send_broadcast(sock, index, frame)
        window_end = min(deadline, time.monotonic() + delay)
        while time.monotonic() < window_end:
            try:
                payload, address, arrived_on = recv_reporting_interface(
                    sock, window_end - time.monotonic())
            except socket.timeout:
                continue
            try:
                reply = parse_reply(payload)
            except DhcpError:
                # Not one of ours; a stray frame on the shared L2 is not fatal.
                continue
            if reply["xid"] != xid or reply["message_type"] not in wanted:
                continue
            reply["arrived_on"] = arrived_on
            reply["from"] = address
            return reply
        delay = min(delay * 2, 2.0)
    raise DhcpError(f"no DHCP reply of type {wanted} within {timeout:.1f}s "
                    f"(xid={xid})")


def install(name: str, own: str, command) -> None:
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        raise DhcpError(f"{name}: `{' '.join(command)}` failed: "
                        f"{(result.stderr or result.stdout).strip()}")


def apply_lease(interface: str, address: str, prefixlen: int, router: str, dns: str) -> None:
    """Install address/prefix, bring the link up, and set the default route."""
    install("flush", interface,
            ["ip", "addr", "flush", "dev", interface, "scope", "global"])
    install("link-up", interface, ["ip", "link", "set", interface, "up"])
    install("address", interface,
            ["ip", "addr", "add", f"{address}/{prefixlen}", "dev", interface])
    install("route", interface,
            ["ip", "route", "replace", "default", "via", router, "dev", interface])
    os.makedirs("/etc", exist_ok=True)
    with open("/etc/resolv.conf", "w", encoding="utf-8") as stream:
        stream.write(f"nameserver {dns}\n")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--interface", default="eth1")
    parser.add_argument("--mac", required=True,
                        help="client MAC used as chaddr, e.g. 02:00:00:00:14:64")
    parser.add_argument("--hostname", default="loimi-client")
    parser.add_argument("--timeout", type=float, default=30.0)
    parser.add_argument("--apply", action="store_true",
                        help="install the lease and write /etc/resolv.conf")
    args = parser.parse_args(argv)

    try:
        mac = bytes(int(part, 16) for part in args.mac.split(":"))
        if len(mac) != 6:
            raise DhcpError("--mac must have six octets")
        index = interface_index(args.interface)
        sock = open_client()
        # A random transaction id: a reused one would let a reply from an
        # earlier attempt satisfy this transaction.
        xid = int.from_bytes(os.urandom(4), "big")
        print(f"LOIMI_DHCP_DISCOVER=xid={xid} interface={args.interface} "
              f"ifindex={index} mac={args.mac}", flush=True)

        discover = build_request(xid, mac, DISCOVER, {
            OPTION_HOSTNAME: args.hostname.encode(),
            OPTION_PARAMETER_REQUEST: PARAMETER_LIST,
        })
        offer = transact(sock, index, xid, discover, (OFFER, NAK), args.timeout)
        if offer["message_type"] == NAK:
            raise DhcpError("server answered DISCOVER with NAK: " + dotted(
                offer["options"].get(OPTION_MESSAGE, b"?")))
        offered = dotted(offer["yiaddr"])
        if offered == "0.0.0.0":
            raise DhcpError("OFFER carries yiaddr 0.0.0.0")
        server_id = offer["options"].get(OPTION_SERVER_IDENTIFIER)
        if server_id is None or len(server_id) != 4:
            raise DhcpError("OFFER carries no server identifier (option 54)")
        if offer["arrived_on"] not in (None, index):
            raise DhcpError(f"OFFER arrived on ifindex {offer['arrived_on']}, "
                            f"not the LAN interface {index}")
        print(f"LOIMI_DHCP_OFFER=address={offered} server_id={dotted(server_id)} "
              f"arrived_on_ifindex={offer['arrived_on']}", flush=True)

        # REQUEST (RFC 2131 §4.3.2 SELECTING): name the server and the address
        # the OFFER proposed; both are broadcast while the client is addressless.
        request = build_request(xid, mac, REQUEST, {
            OPTION_HOSTNAME: args.hostname.encode(),
            OPTION_REQUESTED_ADDRESS: offer["yiaddr"],
            OPTION_SERVER_IDENTIFIER: server_id,
            OPTION_PARAMETER_REQUEST: PARAMETER_LIST,
        })
        ack = transact(sock, index, xid, request, (ACK, NAK), args.timeout)
        if ack["message_type"] == NAK:
            raise DhcpError("server answered REQUEST with NAK: " + dotted(
                ack["options"].get(OPTION_MESSAGE, b"?")))
        if ack["yiaddr"] != offer["yiaddr"]:
            raise DhcpError("ACK yiaddr does not match the OFFER")

        mask = required_ipv4(ack["options"], OPTION_SUBNET_MASK, "subnet mask")
        router = required_ipv4(ack["options"], OPTION_ROUTER, "router")
        dns = required_ipv4(ack["options"], OPTION_DNS, "DNS server")
        lease = ack["options"].get(OPTION_LEASE_TIME)
        lease_seconds = struct.unpack("!I", lease[:4])[0] if lease and len(lease) >= 4 else 0
        prefixlen = bin(int.from_bytes(
            bytes(int(part) for part in mask.split(".")), "big")).count("1")
        if prefixlen == 0:
            raise DhcpError(f"subnet mask {mask} yields a zero-length prefix")
        print(f"LOIMI_DHCP_ACK=address={offered} mask={mask}/{prefixlen} "
              f"router={router} dns={dns} lease_seconds={lease_seconds} "
              f"arrived_on_ifindex={ack['arrived_on']}", flush=True)

        if args.apply:
            apply_lease(args.interface, offered, prefixlen, router, dns)
            print(f"LOIMI_DHCP_APPLIED=interface={args.interface} "
                  f"address={offered}/{prefixlen} router={router} dns={dns}",
                  flush=True)
        sock.close()
        return 0
    except DhcpError as error:
        print(f"LOIMI_DHCP_ERROR={error}", flush=True)
        return 1


if __name__ == "__main__":
    sys.exit(main())
