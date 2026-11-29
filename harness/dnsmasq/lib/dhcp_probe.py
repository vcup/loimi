#!/usr/bin/env python3
"""harness/dnsmasq/lib/dhcp_probe.py

最小 DHCPv4 客户端探针：AF_PACKET 原始帧发 DISCOVER，收 OFFER，再发 REQUEST
收 ACK。只用 Python 标准库，不依赖 scapy / dhclient / udhcpc / busybox。

为什么用 AF_PACKET 而不是 UDP:68：
  隔离 netns 里客户端接口在拿到租约前没有 IPv4 地址，UDP socket 收不到
  dnsmasq 的广播应答（内核无处投递）。AF_PACKET 在链路层收帧，不受 IP 配置
  影响，这也是真实 DHCP 客户端的做法。

退出码：
  0  DORA 完整（DISCOVER → OFFER → REQUEST → ACK）
  3  只拿到 DHCPOFFER（冒烟测试最低要求）
  4  未收到任何 DHCP 应答
  5  环境错误（AF_PACKET 不可用等）

环境变量：
  IFACE          发送接口，默认 cli0
  SMAC           客户端 MAC，默认 020000530001
  XID            transaction id，默认随机
  PROBE_TIMEOUT  等待秒数，默认 8
"""

import os
import socket
import struct
import sys
import time

IFACE = os.environ.get("IFACE", "cli0")
SMAC = bytes.fromhex(os.environ.get("SMAC", "020000530001"))
XID = int(os.environ.get("XID", "0"), 0) or (int.from_bytes(os.urandom(4), "big") & 0xFFFFFFFF)
TIMEOUT = float(os.environ.get("PROBE_TIMEOUT", "8"))

BOOTREQUEST, BOOTREPLY = 1, 2
DHCPDISCOVER, DHCPOFFER, DHCPREQUEST, DHCPACK, DHCPNAK = 1, 2, 3, 5, 6
MAGIC = b"\x63\x82\x53\x63"
ETH_P_ALL = 0x0003

EXIT_DORA = 0
EXIT_OFFER_ONLY = 3
EXIT_NO_REPLY = 4
EXIT_ENV = 5


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


def build_bootp(ciaddr=b"\0\0\0\0", yiaddr=b"\0\0\0\0",
                siaddr=b"\0\0\0\0", giaddr=b"\0\0\0\0"):
    pkt = struct.pack(
        "!BBBBIHH4s4s4s4s", BOOTREQUEST, 1, 6, 0,
        XID, 0, 0x8000, ciaddr, yiaddr, siaddr, giaddr,
    )
    pkt += SMAC + b"\0" * 10      # chaddr(16)
    pkt += b"\0" * 64             # sname
    pkt += b"\0" * 128            # file
    return pkt + MAGIC


def build_dhcp(msg_type, extra=(), **kwargs):
    pkt = build_bootp(**kwargs)
    for code, value in [(53, bytes([msg_type]))] + list(extra):
        pkt += bytes([code, len(value)]) + value
    return pkt + b"\xff"


def send_frame(sock, payload, sport=68, dport=67):
    udp_len = 8 + len(payload)
    udp = struct.pack("!HHHH", sport, dport, udp_len, 0) + payload
    ip_len = 20 + udp_len
    iph = struct.pack(
        "!BBHHHBBH4s4s", 0x45, 0, ip_len, 0, 0, 64, 17, 0,
        socket.inet_aton("0.0.0.0"), socket.inet_aton("255.255.255.255"),
    )
    iph = iph[:10] + struct.pack("!H", checksum(iph)) + iph[12:]
    sock.send(b"\xff" * 6 + SMAC + b"\x08\x00" + iph + udp)


def parse_reply(frame):
    """返回 (opts, yiaddr) 或 None。yiaddr 取 BOOTP 负载里的，不是 IP 头。"""
    if len(frame) < 42 or frame[12:14] != b"\x08\x00":
        return None
    ihl = (frame[14] & 0x0F) * 4
    if frame[14 + 9] != 17:                        # 只看 UDP
        return None
    dhcp = frame[14 + ihl + 8:]
    if len(dhcp) < 240 or dhcp[236:240] != MAGIC:
        return None
    if struct.unpack("!I", dhcp[4:8])[0] != XID:   # 丢弃他人报文
        return None
    if dhcp[0] != BOOTREPLY:
        return None
    yiaddr = socket.inet_ntoa(dhcp[16:20])
    opts, i = {}, 240
    while i < len(dhcp):
        code = dhcp[i]
        if code == 255:
            break
        if code == 0:
            i += 1
            continue
        if i + 1 >= len(dhcp):
            break
        length = dhcp[i + 1]
        opts[code] = dhcp[i + 2:i + 2 + length]
        i += 2 + length
    return opts, yiaddr


def main():
    try:
        sock = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ETH_P_ALL))
        sock.bind((IFACE, 0))
    except PermissionError as exc:
        print("PROBE_ENV_ERROR AF_PACKET 不可用：%s" % exc, flush=True)
        return EXIT_ENV
    except OSError as exc:
        print("PROBE_ENV_ERROR 绑定 %s 失败：%s" % (IFACE, exc), flush=True)
        return EXIT_ENV

    sock.settimeout(0.5)
    print("probe: iface=%s smac=%s xid=%08x" % (IFACE, SMAC.hex(":"), XID), flush=True)

    send_frame(sock, build_dhcp(
        DHCPDISCOVER,
        extra=[
            (55, bytes([1, 3, 6, 15, 28, 51, 54, 58, 59])),  # PRL
            (61, b"\x01" + SMAC),                            # client-id
            (12, b"loimi-probe"),                            # hostname
        ],
    ))
    print("probe: sent DHCPDISCOVER", flush=True)

    offer_yiaddr = None
    deadline = time.time() + TIMEOUT
    while time.time() < deadline:
        try:
            frame = sock.recv(4096)
        except socket.timeout:
            continue
        parsed = parse_reply(frame)
        if not parsed:
            continue
        opts, yiaddr = parsed
        msg_type = opts.get(53, b"\0")[0]

        if msg_type == DHCPOFFER and offer_yiaddr is None:
            offer_yiaddr = yiaddr
            server_id = opts.get(54, b"\0\0\0\0")
            print(
                "probe: DHCPOFFER yiaddr=%s server-id=%s lease-time=%ss"
                % (yiaddr, socket.inet_ntoa(server_id),
                   int.from_bytes(opts.get(51, b"\0\0\0\0"), "big")),
                flush=True,
            )
            send_frame(sock, build_dhcp(
                DHCPREQUEST,
                extra=[
                    (54, server_id),                  # server identifier
                    (50, socket.inet_aton(yiaddr)),   # requested IP
                    (55, bytes([1, 3, 6, 51, 54])),
                    (61, b"\x01" + SMAC),
                ],
            ))
            print("probe: sent DHCPREQUEST %s" % yiaddr, flush=True)
        elif msg_type == DHCPACK:
            print("probe: DHCPACK yiaddr=%s" % yiaddr, flush=True)
            print("PROBE_RESULT DORA_COMPLETE", flush=True)
            return EXIT_DORA
        elif msg_type == DHCPNAK:
            print("probe: DHCPNAK message=%r" % opts.get(56, b""), flush=True)

    if offer_yiaddr:
        print("probe: 仅收到 DHCPOFFER，无 ACK", flush=True)
        print("PROBE_RESULT OFFER_ONLY", flush=True)
        return EXIT_OFFER_ONLY

    print("probe: 未收到任何 DHCP 应答", flush=True)
    print("PROBE_RESULT NO_REPLY", flush=True)
    return EXIT_NO_REPLY


if __name__ == "__main__":
    sys.exit(main())
