#!/usr/bin/env python3
"""harness/dnsmasq/cases/dhcp-probe.py

来源：/home/vcup/projects/loimi/.scratch/dhcp-probe.py（实验记录期探针，SHA256 前缀
84cc5df5…f88f593，见 docs/research/dnsmasq-dhcp-experiments.md §3 资产表）。
迁移原因：原文件被 .scratch/*.sh 以绝对路径引用，且其中 matrix9/matrix10 把探针函数内联
成 heredoc 后仍硬编码该路径。本副本进入仓库后，cases/*.sh 通过同目录相对路径调用它，
不再依赖 .scratch 或 /tmp。代码本身未改动——它不含任何克隆路径。
用法：--iface/--mac/--timeout 等见下方 argparse；cases/*.sh 与 pxemode 实验都 import 它。

Wire-level DHCPv4 / PXE probe client.

Sends a real DHCP DISCOVER/REQUEST on an AF_PACKET raw socket and captures the
OFFER/ACK/NAK reply, then reports the exact boot-relevant fields:

  - header: yiaddr, siaddr, file (BOOTP filename), sname
  - options: 53 message type, 54 server id, 66 TFTP server name,
             67 bootfile name, 93 client arch, 175 iPXE encapsulated,
             43 vendor-encapsulated, 60 vendor class

This is the feedback loop for DHCP/PXE boot-path bugs: it asserts on the
specific boot payload a PXE/iPXE firmware actually consumes, not merely that a
reply arrived.
"""
import argparse
import socket
import struct
import sys
import time

ETH_P_IP = 0x0800
ETH_P_ALL = 0x0003

BOOTREQUEST, BOOTREPLY = 1, 2
DHCPDISCOVER, DHCPOFFER = 1, 2
DHCPREQUEST, DHCPACK, DHCPNAK = 3, 5, 6

MAGIC = b"\x63\x82\x53\x63"

PXE_ARCH = {
    0: "BIOS x86",
    6: "UEFI x86-64",
    7: "UEFI x86-64 (alt)",
    9: "UEFI x86-64 http",
    10: "ARM64 UEFI",
    11: "ARM32 UEFI",
}

OPTION_NAMES = {
    1: "subnet-mask",
    3: "router",
    6: "domain-name-server",
    12: "host-name",
    15: "domain-name",
    43: "vendor-encapsulated",
    51: "lease-time",
    54: "server-identifier",
    55: "parameter-request-list",
    60: "vendor-class-identifier",
    66: "tftp-server-name",
    67: "bootfile-name",
    77: "user-class",
    82: "relay-agent-information",
    93: "client-system-architecture",
    94: "client-network-interface",
    97: "client-machine-identifier",
    175: "ipxe-encapsulated",
    119: "domain-search",
}


def parse_options(payload):
    """Parse DHCP options into an ordered list of (code, raw bytes)."""
    out, i = [], 0
    while i < len(payload):
        code = payload[i]
        if code == 0:            # pad
            i += 1
            continue
        if code == 255:          # end
            break
        if i + 1 >= len(payload):
            break
        ln = payload[i + 1]
        val = payload[i + 2:i + 2 + ln]
        out.append((code, val))
        i += 2 + ln
    return out


def parse_reply(raw, dst_port=68, src_port=67):
    """Decode a full Ethernet/IP/UDP DHCP reply. Returns a dict or None."""
    if len(raw) < 14 + 20 + 8 + 240:
        return None
    eth_type = struct.unpack("!H", raw[12:14])[0]
    if eth_type != ETH_P_IP:
        return None
    ip = raw[14:]
    ihl = (ip[0] & 0x0F) * 4
    if ip[9] != 17:              # UDP
        return None
    udp = ip[ihl:]
    sport, dport, _ln, _ck = struct.unpack("!HHHH", udp[:8])
    payload = udp[8:]
    if dport != dst_port and sport != src_port:
        return None
    if len(payload) < 240 or payload[236:240] != MAGIC:
        return None

    boot = payload[:236]
    op, htype, hlen, hops = boot[0], boot[1], boot[2], boot[3]
    xid = struct.unpack("!I", boot[4:8])[0]
    yiaddr = socket.inet_ntoa(boot[16:20])
    siaddr = socket.inet_ntoa(boot[20:24])
    giaddr = socket.inet_ntoa(boot[24:28])
    chaddr = boot[28:28 + hlen]
    sname = boot[44:108].split(b"\x00")[0].decode("latin1")
    bootfile = boot[108:236].split(b"\x00")[0].decode("latin1")
    opts = parse_options(payload[240:])
    return {
        "op": op, "xid": xid, "yiaddr": yiaddr, "siaddr": siaddr,
        "giaddr": giaddr, "chaddr": chaddr.hex(":"), "sname": sname,
        "file": bootfile, "options": opts, "sport": sport,
    }


def build_packet(xid, mac, msg_type, opts_extra, ciaddr="0.0.0.0",
                 requested_ip=None, dst_port=67, src_port=68):
    """Build an Ethernet frame carrying a DHCP client message."""
    boot = bytearray(236)
    boot[0] = BOOTREQUEST
    boot[1] = 1                       # htype ethernet
    boot[2] = 6                       # hlen
    boot[3] = 0                       # hops
    boot[4:8] = struct.pack("!I", xid)
    boot[10:12] = struct.pack("!H", 0x8000)   # broadcast flag
    boot[12:16] = socket.inet_aton(ciaddr)
    boot[28:34] = mac

    opts = bytearray(MAGIC)
    def add(code, val):
        if isinstance(val, str):
            val = val.encode()
        opts.extend(bytes([code, len(val)]) + val)

    add(53, bytes([msg_type]))
    if requested_ip:
        add(50, socket.inet_aton(requested_ip))
    for code, val in opts_extra:
        add(code, val)
    opts.append(255)

    payload = bytes(boot) + bytes(opts)
    # UDP header
    udp_len = 8 + len(payload)
    udp = struct.pack("!HHHH", src_port, dst_port, udp_len, 0) + payload
    # IP header
    ip_len = 20 + len(udp)
    iph = struct.pack("!BBHHHBBH4s4s", 0x45, 0, ip_len, 0, 0, 64, 17, 0,
                      socket.inet_aton("0.0.0.0"),
                      socket.inet_aton("255.255.255.255"))
    iph = iph[:10] + struct.pack("!H", ip_checksum(iph)) + iph[12:]
    # Ethernet broadcast
    eth = b"\xff" * 6 + mac + struct.pack("!H", ETH_P_IP)
    return eth + iph + udp


def ip_checksum(header):
    s = 0
    for i in range(0, len(header), 2):
        s += (header[i] << 8) + (header[i + 1] if i + 1 < len(header) else 0)
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return (~s) & 0xFFFF


def summarize(reply):
    lines = []
    mt = dict(reply["options"]).get(53, b"")
    mt = mt[0] if mt else None
    mt_name = {1: "DISCOVER", 2: "OFFER", 3: "REQUEST", 4: "DECLINE",
               5: "ACK", 6: "NAK", 7: "RELEASE", 8: "INFORM"}.get(mt, f"?{mt}")
    lines.append(f"  message-type      : {mt} ({mt_name})")
    lines.append(f"  yiaddr            : {reply['yiaddr']}")
    lines.append(f"  siaddr (next-svr) : {reply['siaddr']}")
    lines.append(f"  file (BOOTP)      : {reply['file']!r}")
    lines.append(f"  sname (BOOTP)     : {reply['sname']!r}")
    lines.append(f"  server port       : {reply['sport']}")
    lines.append("  options:")
    for code, val in reply["options"]:
        name = OPTION_NAMES.get(code, "?")
        shown = val.hex()
        if code in (66, 67, 60, 12, 15):
            shown = f"{val.decode('latin1')!r}"
        elif code == 93 and len(val) == 2:
            arch = struct.unpack("!H", val)[0]
            shown = f"{arch} ({PXE_ARCH.get(arch, 'unknown')})"
        elif code in (1, 3, 6, 54) and len(val) % 4 == 0:
            shown = ",".join(socket.inet_ntoa(val[i:i + 4])
                             for i in range(0, len(val), 4))
        elif code == 51 and len(val) == 4:
            shown = f"{struct.unpack('!I', val)[0]}s"
        elif code == 53 and val:
            shown = f"{val[0]}"
        lines.append(f"    {code:3d} {name:32s} {shown}")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--iface", required=True, help="interface to send/receive on")
    ap.add_argument("--mac", default="52:54:00:11:22:33")
    ap.add_argument("--arch", type=int, default=None,
                    help="PXE client system architecture (option 93)")
    ap.add_argument("--vendor-class", default=None, help="option 60")
    ap.add_argument("--user-class", default=None,
                    help="option 77, e.g. 'iPXE'")
    ap.add_argument("--ipxe175", action="store_true",
                    help="send option 175 (iPXE encapsulated); dhcp-match "
                         "set:ipxe,175 keys on THIS, not option 77")
    ap.add_argument("--request-options", default="1,3,6,15,51,54,67",
                    help="comma list for option 55")
    ap.add_argument("--msg-type", type=int, default=None,
                    help="override DHCP message type: 3=REQUEST is required "
                         "for the PXE boot-server (port 4011) exchange")
    ap.add_argument("--dst-port", type=int, default=67,
                    help="server UDP port; 4011 for the PXE ProxyDHCP "
                         "second exchange that UEFI clients are redirected to")
    ap.add_argument("--src-port", type=int, default=68)
    ap.add_argument("--ciaddr", default="0.0.0.0",
                    help="client IP in header ciaddr; the port-4011 PXE "
                         "boot-server exchange requires this to be in-subnet")
    ap.add_argument("--pxe-boot-item", default=None,
                    help="TYPE,LAYER -> send option 43 sub-option 71 "
                         "(PXE boot item), required by dnsmasq on port 4011")
    ap.add_argument("--timeout", type=float, default=3.0)
    ap.add_argument("--expect", default=None,
                    help="substring that must appear in the summary; "
                         "exit 1 when absent (red-capable assertion)")
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    mac = bytes.fromhex(args.mac.replace(":", ""))
    xid = int.from_bytes(__import__("os").urandom(4), "big")

    extras = []
    if args.request_options:
        extras.append((55, bytes(int(c) for c in args.request_options.split(","))))
    if args.arch is not None:
        extras.append((93, struct.pack("!H", args.arch)))
    if args.vendor_class:
        extras.append((60, args.vendor_class))
    if args.user_class:
        extras.append((77, args.user_class))
    if args.ipxe175:
        extras.append((175, b"\x01"))

    sock = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ETH_P_ALL))
    sock.bind((args.iface, 0))
    sock.settimeout(0.2)

    if args.pxe_boot_item:
        t, l = (int(x) for x in args.pxe_boot_item.split(","))
        extras.append((43, bytes([71, 4, t, l, 0, 0])))

    first_type = args.msg_type if args.msg_type is not None else DHCPDISCOVER
    pkt = build_packet(xid, mac, first_type, extras, ciaddr=args.ciaddr,
                       dst_port=args.dst_port, src_port=args.src_port)
    sock.send(pkt)

    deadline = time.time() + args.timeout
    seen = []
    while time.time() < deadline:
        try:
            raw, addr = sock.recvfrom(4096)
        except socket.timeout:
            continue
        if addr[2] == socket.PACKET_OUTGOING:
            continue
        r = parse_reply(raw, dst_port=args.src_port, src_port=args.dst_port)
        if r and r["xid"] == xid:
            seen.append(r)

    if not seen:
        print(f"NO REPLY for xid=0x{xid:08x} on {args.iface}", file=sys.stderr)
        return 2

    offers = [r for r in seen
              if dict(r["options"]).get(53, b"\xff")[0] == DHCPOFFER]
    if len(offers) > 1:
        print(f"MULTI-OFFER: {len(offers)} DHCPOFFERs answered one DISCOVER:")
        for i, o in enumerate(offers, 1):
            sid = dict(o["options"]).get(54, b"")
            sid = socket.inet_ntoa(sid) if len(sid) == 4 else "?"
            print(f"  [{i}] server-id={sid} yiaddr={o['yiaddr']} "
                  f"siaddr={o['siaddr']} file={o['file']!r}")
        print()

    offer = seen[0]
    print(f"DISCOVER -> reply on {args.iface} (xid=0x{xid:08x})")
    text = summarize(offer)
    print(text)

    # Complete the exchange with a REQUEST for the offered address so ACK-path
    # options are exercised too.
    yiaddr = offer["yiaddr"]
    if yiaddr != "0.0.0.0" and first_type == DHCPDISCOVER:
        req = build_packet(xid, mac, DHCPREQUEST, extras, requested_ip=yiaddr,
                           dst_port=args.dst_port, src_port=args.src_port)
        sock.send(req)
        deadline = time.time() + args.timeout
        ack = None
        while time.time() < deadline:
            try:
                raw, addr = sock.recvfrom(4096)
            except socket.timeout:
                continue
            if addr[2] == socket.PACKET_OUTGOING:
                continue
            r = parse_reply(raw, dst_port=args.src_port, src_port=args.dst_port)
            if r and r["xid"] == xid and \
                    dict(r["options"]).get(53, b"\x00")[0] in (DHCPACK, DHCPNAK):
                ack = r
                break
        if ack:
            print("\nREQUEST -> reply")
            print(summarize(ack))
            text += "\n" + summarize(ack)
        else:
            print("\nREQUEST -> no ACK/NAK", file=sys.stderr)

    if args.expect:
        if args.expect in text:
            print(f"\nASSERT OK: found {args.expect!r}")
            return 0
        print(f"\nASSERT FAILED: {args.expect!r} absent", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
