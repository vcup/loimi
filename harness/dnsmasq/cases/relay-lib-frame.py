#!/usr/bin/env python3
"""cases/relay-lib-frame.py

AF_PACKET DHCPv4 报文构造 / 解析 / 嗅探 / 客户端收敛器（仅标准库）。

与 lib/dhcp_probe.py 的关系：dhcp_probe.py 是冒烟测试用的最小客户端，字段写死。
本文件是 cases/ 下 relay-/lease-/script-/alloc- 用例共用的构建块，额外支持：

  * 任意 BOOTP 头字段（giaddr / ciaddr / flags / siaddr / sname / file）
  * 任意附加 option（含 option 82 子选项、vendor class、client-id、PRL）
  * RELEASE / INFORM / LEASEQUERY（RFC 4388 类型 10）报文
  * 被动嗅探模式：把网段上看到的 DHCP 帧逐条输出为 JSON 行
  * 客户端收敛模式：DISCOVER→(OFFER)→REQUEST→(ACK) 并把每条应答原文解析出来

输出全部是 JSON Lines（一行一帧），便于用例脚本用 grep/cut 取字段。

用法见 --help。证据边界同 harness/dnsmasq/README.md §0：
合成报文只证明"这份二进制在这个内核 + 这份配置下会这样应答"。
"""

import argparse
import json
import os
import socket
import struct
import sys
import time

MAGIC = b"\x63\x82\x53\x63"
ETH_P_ALL = 0x0003
BOOTREQUEST, BOOTREPLY = 1, 2

MSG_NAMES = {
    1: "DISCOVER", 2: "OFFER", 3: "REQUEST", 4: "DECLINE", 5: "ACK",
    6: "NAK", 7: "RELEASE", 8: "INFORM", 9: "FORCERENEW",
    10: "LEASEQUERY", 11: "LEASEUNASSIGNED", 12: "LEASEUNKNOWN", 13: "LEASEACTIVE",
}


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


def ip2b(s):
    return socket.inet_aton(s)


def parse_opts(buf, off=240):
    """返回 (opts dict, raw_end_offset)。code 0/255 终止规则按 RFC 2132。"""
    opts = {}
    i = off
    while i < len(buf):
        code = buf[i]
        if code == 255:
            break
        if code == 0:
            i += 1
            continue
        if i + 1 >= len(buf):
            break
        ln = buf[i + 1]
        opts[code] = buf[i + 2:i + 2 + ln]
        i += 2 + ln
    return opts, i


def subopts(v):
    out = {}
    j = 0
    while j + 1 < len(v):
        sc = v[j]
        sl = v[j + 1]
        out[sc] = v[j + 2:j + 2 + sl]
        j += 2 + sl
    return out


def parse_frame(frame, direction="rx"):
    """解析一条以太帧；非 DHCPv4 返回 None。"""
    if len(frame) < 42 or frame[12:14] != b"\x08\x00":
        return None
    ihl = (frame[14] & 0x0F) * 4
    if frame[14 + 9] != 17:
        return None
    ip = frame[14:14 + ihl]
    udp = frame[14 + ihl:]
    if len(udp) < 8:
        return None
    sport, dport = struct.unpack("!HH", udp[:4])
    dhcp = udp[8:]
    if len(dhcp) < 240 or dhcp[236:240] != MAGIC:
        return None

    rec = {
        "ev": direction,
        "ts": round(time.time(), 4),
        "eth_dst": frame[0:6].hex(":"),
        "eth_src": frame[6:12].hex(":"),
        "ip_src": socket.inet_ntoa(ip[12:16]),
        "ip_dst": socket.inet_ntoa(ip[16:20]),
        "udp_sport": sport,
        "udp_dport": dport,
        "op": dhcp[0],
        "xid": "%08x" % struct.unpack("!I", dhcp[4:8])[0],
        "secs": struct.unpack("!H", dhcp[8:10])[0],
        "bcast_flag": bool(struct.unpack("!H", dhcp[10:12])[0] & 0x8000),
        "ciaddr": socket.inet_ntoa(dhcp[12:16]),
        "yiaddr": socket.inet_ntoa(dhcp[16:20]),
        "siaddr": socket.inet_ntoa(dhcp[20:24]),
        "giaddr": socket.inet_ntoa(dhcp[24:28]),
        "chaddr": dhcp[28:44][:dhcp[2] if 0 < dhcp[2] <= 16 else 6].hex(":"),
        "hlen": dhcp[2],
        "hops": dhcp[3],
        "bootp_file": dhcp[108:236].split(b"\0")[0].decode("latin1"),
        "bootp_sname": dhcp[44:108].split(b"\0")[0].decode("latin1"),
    }
    opts, _ = parse_opts(dhcp)
    rec["opt_nums"] = sorted(opts.keys())
    mt = opts.get(53, b"\0")[0]
    rec["msg_type"] = mt
    rec["msg"] = MSG_NAMES.get(mt, "TYPE%d" % mt)
    if 54 in opts:
        rec["server_id"] = socket.inet_ntoa(opts[54])
    if 51 in opts:
        rec["lease_time"] = struct.unpack("!I", opts[51])[0]
    if 1 in opts:
        rec["netmask"] = socket.inet_ntoa(opts[1])
    if 3 in opts:
        rec["router"] = socket.inet_ntoa(opts[3])
    if 6 in opts:
        rec["dns"] = [socket.inet_ntoa(opts[6][k:k + 4]) for k in range(0, len(opts[6]) - 3, 4)]
    if 12 in opts:
        rec["hostname"] = opts[12].decode("latin1")
    if 15 in opts:
        rec["domain"] = opts[15].decode("latin1")
    if 28 in opts:
        rec["broadcast"] = socket.inet_ntoa(opts[28])
    if 55 in opts:
        rec["prl"] = list(opts[55])
    if 57 in opts:
        rec["max_msg_size"] = struct.unpack("!H", opts[57])[0]
    if 60 in opts:
        rec["vendor_class"] = opts[60].decode("latin1")
    if 61 in opts:
        rec["client_id"] = opts[61].hex(":")
    if 66 in opts:
        rec["opt66"] = opts[66].decode("latin1")
    if 67 in opts:
        rec["opt67"] = opts[67].decode("latin1")
    if 43 in opts:
        rec["opt43"] = opts[43].hex(":")
    if 82 in opts:
        rec["opt82_hex"] = opts[82].hex(":")
        rec["opt82"] = {str(k): v.hex(":") for k, v in subopts(opts[82]).items()}
    if 56 in opts:
        rec["message"] = opts[56].decode("latin1")
    if 93 in opts:
        rec["client_arch"] = list(opts[93])
    rec["len"] = len(dhcp)
    return rec


def build_pkt(op, xid, mac, ciaddr="0.0.0.0", yiaddr="0.0.0.0",
              siaddr="0.0.0.0", giaddr="0.0.0.0", flags=0x8000, hops=0,
              sname=b"", bootfile=b"", opts=()):
    p = struct.pack("!BBBBIHH4s4s4s4s", op, 1, 6, hops, xid, 0, flags,
                    ip2b(ciaddr), ip2b(yiaddr), ip2b(siaddr), ip2b(giaddr))
    p += mac + b"\0" * (16 - len(mac))
    p += sname.ljust(64, b"\0")[:64]
    p += bootfile.ljust(128, b"\0")[:128]
    p += MAGIC
    for code, val in opts:
        p += bytes([code, len(val)]) + val
    return p + b"\xff"


def send_udp(sock, payload, sport, dport, dstip, srcip="0.0.0.0",
             dstmac=b"\xff" * 6, srcmac=b"\x02\x00\x00\x00\x00\x01"):
    ul = 8 + len(payload)
    udp = struct.pack("!HHHH", sport, dport, ul, 0) + payload
    il = 20 + ul
    iph = struct.pack("!BBHHHBBH4s4s", 0x45, 0, il, 0, 0, 64, 17, 0,
                      ip2b(srcip), ip2b(dstip))
    iph = iph[:10] + struct.pack("!H", checksum(iph)) + iph[12:]
    sock.send(dstmac + srcmac + b"\x08\x00" + iph + udp)


def open_sock(iface):
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ETH_P_ALL))
    s.bind((iface, 0))
    return s


# --------------------------------------------------------------- 嗅探

def cmd_sniff(a):
    s = open_sock(a.iface)
    s.settimeout(0.25)
    out = open(a.out, "w") if a.out else sys.stdout
    deadline = time.time() + a.secs
    n = 0
    while time.time() < deadline:
        try:
            frame = s.recv(4096)
        except socket.timeout:
            continue
        rec = parse_frame(frame)
        if not rec:
            continue
        # relay↔server 方向两端端口都是 67（dnsmasq 把 server 回包发到 67），
        # 所以判定条件必须是"出现过 67 或 68"，不能要求两者都在。
        if 67 not in (rec["udp_sport"], rec["udp_dport"]) and \
           68 not in (rec["udp_sport"], rec["udp_dport"]):
            continue
        rec["iface"] = a.iface
        out.write(json.dumps(rec, sort_keys=True) + "\n")
        out.flush()
        n += 1
        if a.count and n >= a.count:
            break
    if a.out:
        out.close()
    return 0


# --------------------------------------------------------------- 客户端

def opt_list(a, extra):
    """构造报文 option 列表。"""
    o = [(53, bytes([a.msg_code]))]
    if a.hostname:
        o.append((12, a.hostname.encode()))
    if a.client_id:
        if a.client_id.startswith("0x"):
            o.append((61, bytes.fromhex(a.client_id[2:])))
        elif a.client_id == "auto":
            o.append((61, b"\x01" + a.macb))
        else:
            o.append((61, a.client_id.encode()))
    if a.vendor_class:
        o.append((60, a.vendor_class.encode()))
    if a.prl:
        o.append((55, bytes(int(x, 0) for x in a.prl.split(","))))
    if a.server_id_opt:
        o.append((54, ip2b(a.server_id_opt)))
    if a.requested_ip:
        o.append((50, ip2b(a.requested_ip)))
    if a.opt82:
        o.append((82, bytes.fromhex(a.opt82.replace(":", ""))))
    for spec in extra:
        if isinstance(spec, tuple):
            o.append(spec)
        else:
            code, _, val = spec.partition("=")
            o.append((int(code, 0), bytes.fromhex(val)))
    return o


def cmd_client(a):
    s = open_sock(a.iface)
    s.settimeout(0.2)
    a.macb = bytes.fromhex(a.mac.replace(":", ""))
    mac = a.macb
    xid = int(a.xid, 0) if a.xid else (int.from_bytes(os.urandom(4), "big") & 0xFFFFFFFF)
    out = open(a.out, "w") if a.out else sys.stdout

    def emit(rec):
        out.write(json.dumps(rec, sort_keys=True) + "\n")
        out.flush()

    def send(msg_code, **kw):
        saved = a.msg_code
        a.msg_code = msg_code
        body = build_pkt(BOOTREQUEST, xid, mac,
                         ciaddr=kw.get("ciaddr", "0.0.0.0"),
                         giaddr=kw.get("giaddr", "0.0.0.0"),
                         flags=kw.get("flags", a.flags),
                         opts=opt_list(a, kw.get("extra", [])))
        a.msg_code = saved
        send_udp(s, body, 68, 67, kw.get("dstip", "255.255.255.255"),
                 srcip=kw.get("srcip", "0.0.0.0"),
                 dstmac=kw.get("dstmac", b"\xff" * 6), srcmac=mac)
        parsed = parse_frame(b"\xff" * 6 + mac + b"\x08\x00" +
                             struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + 8 + len(body), 0, 0, 64, 17, 0,
                                         ip2b(kw.get("srcip", "0.0.0.0")),
                                         ip2b(kw.get("dstip", "255.255.255.255"))) +
                             struct.pack("!HHHH", 68, 67, 8 + len(body), 0) + body, "tx")
        if parsed:
            parsed["msg"] = MSG_NAMES.get(msg_code, str(msg_code))
            parsed["xid"] = "%08x" % xid
            emit(parsed)

    mode = a.mode
    if mode == "discover":
        send(1)
        want_ack = False
    elif mode == "dora":
        send(1)
        want_ack = True
    elif mode == "request-select":
        send(3, extra=[], dstip="255.255.255.255")
        want_ack = True
    elif mode == "request-renew":
        # 单播续租：源地址必须是 ciaddr，否则服务端 rp_filter 丢 martian source
        send(3, ciaddr=a.ciaddr, dstip=a.dstip, srcip=a.ciaddr,
             dstmac=bytes.fromhex(a.dstmac.replace(":", "")) if a.dstmac else b"\xff" * 6)
        want_ack = True
    elif mode == "request-init-reboot":
        send(3, extra=[], dstip="255.255.255.255")
        want_ack = True
    elif mode == "release":
        # 单播 RELEASE：同上，源地址用 ciaddr
        send(7, ciaddr=a.ciaddr, dstip=a.dstip, srcip=a.ciaddr,
             dstmac=bytes.fromhex(a.dstmac.replace(":", "")) if a.dstmac else b"\xff" * 6)
        want_ack = False
    elif mode == "inform":
        send(8, ciaddr=a.ciaddr, dstip=a.dstip, srcip=a.ciaddr,
             dstmac=bytes.fromhex(a.dstmac.replace(":", "")) if a.dstmac else b"\xff" * 6)
        want_ack = False
    elif mode == "leasequery":
        a.msg_code = 10
        body = build_pkt(BOOTREQUEST, xid, mac, ciaddr=a.ciaddr,
                         giaddr=a.giaddr, flags=0, opts=opt_list(a, []))
        # 用普通 UDP socket 发：leasequery 应答单播回源地址
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        u.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        u.bind((a.srcip, a.srcport))
        u.sendto(body, (a.dstip, 67))
        emit({"ev": "tx", "msg": "LEASEQUERY", "xid": "%08x" % xid,
              "ip_src": a.srcip, "ip_dst": a.dstip, "udp_sport": a.srcport,
              "udp_dport": 67, "ciaddr": a.ciaddr, "giaddr": a.giaddr,
              "chaddr": a.mac})
        u.settimeout(a.secs)
        try:
            data, peer = u.recvfrom(4096)
            rec = {"ev": "rx", "msg": "LEASEQUERY_REPLY", "xid": "%08x" % xid,
                   "ip_src": peer[0], "udp_dport": peer[1], "raw_hex": data.hex()}
            opts, _ = parse_opts(data)
            mt = opts.get(53, b"\0")[0]
            rec["msg"] = MSG_NAMES.get(mt, "TYPE%d" % mt)
            rec["ciaddr"] = socket.inet_ntoa(data[12:16])
            rec["chaddr"] = data[28:34].hex(":")
            rec["opt_nums"] = sorted(opts.keys())
            if 51 in opts:
                rec["lease_time"] = struct.unpack("!I", opts[51])[0]
            if 54 in opts:
                rec["server_id"] = socket.inet_ntoa(opts[54])
            if 61 in opts:
                rec["client_id"] = opts[61].hex(":")
            if 82 in opts:
                rec["opt82_hex"] = opts[82].hex(":")
            emit(rec)
        except socket.timeout:
            emit({"ev": "rx", "msg": "NO_REPLY", "xid": "%08x" % xid})
        out.close() if a.out else None
        return 0
    else:
        raise SystemExit("unknown --mode %s" % mode)

    offer = None
    sent_req = False
    deadline = time.time() + a.secs
    got_ack = False
    next_retx = time.time() + a.retrans
    retx_count = 0
    while time.time() < deadline:
        # 真实 DHCP 客户端会重传；--retrans 0 表示只发一次（用于观察单发丢失率）
        if a.retrans > 0 and mode in ("discover", "dora") and not sent_req \
                and time.time() >= next_retx and retx_count < a.retrans_max:
            send(1)
            retx_count += 1
            next_retx = time.time() + a.retrans
            print("CLIENT_RETRANSMIT discover n=%d" % retx_count, flush=True)
        try:
            frame = s.recv(4096)
        except socket.timeout:
            continue
        rec = parse_frame(frame)
        if not rec:
            continue
        if rec["xid"] != "%08x" % xid or rec["op"] != BOOTREPLY:
            continue
        emit(rec)
        if rec["msg"] == "OFFER" and want_ack and not sent_req and mode == "dora":
            offer = rec["yiaddr"]
            a.server_id_opt = rec.get("server_id")
            a.requested_ip = offer
            send(3, extra=[(54, ip2b(rec["server_id"])) if rec.get("server_id") else (54, b"\0\0\0\0")])
            sent_req = True
        elif rec["msg"] == "ACK":
            got_ack = True
            if mode in ("dora", "request-select", "request-renew", "request-init-reboot"):
                break
    if a.out:
        out.close()
    print("CLIENT_RESULT mode=%s xid=%08x ack=%s offer=%s retx=%d" %
          (a.mode, xid, "1" if got_ack else "0", offer or "-", retx_count))
    return 0 if (got_ack or mode in ("discover", "release", "inform")) else 4


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)

    sn = sub.add_parser("sniff")
    sn.add_argument("--iface", required=True)
    sn.add_argument("--secs", type=float, default=8)
    sn.add_argument("--count", type=int, default=0)
    sn.add_argument("--out", default="")
    sn.set_defaults(func=cmd_sniff)

    cl = sub.add_parser("client")
    cl.add_argument("--iface", required=True)
    cl.add_argument("--mac", required=True)
    cl.add_argument("--xid", default="")
    cl.add_argument("--mode", default="dora",
                    choices=["discover", "dora", "request-select", "request-renew",
                             "request-init-reboot", "release", "inform", "leasequery"])
    cl.add_argument("--hostname", default="")
    cl.add_argument("--client-id", dest="client_id", default="auto")
    cl.add_argument("--no-client-id", dest="client_id", action="store_const", const="")
    cl.add_argument("--vendor-class", dest="vendor_class", default="")
    cl.add_argument("--prl", default="")
    cl.add_argument("--server-id-opt", dest="server_id_opt", default="")
    cl.add_argument("--requested-ip", dest="requested_ip", default="")
    cl.add_argument("--ciaddr", default="0.0.0.0")
    cl.add_argument("--giaddr", default="0.0.0.0")
    cl.add_argument("--dstip", default="255.255.255.255")
    cl.add_argument("--dstmac", default="")
    cl.add_argument("--srcip", default="0.0.0.0")
    cl.add_argument("--srcport", type=int, default=6767)
    cl.add_argument("--opt82", default="")
    cl.add_argument("--no-bcast-flag", dest="flags", action="store_const", const=0)
    cl.add_argument("--secs", type=float, default=6)
    cl.add_argument("--retrans", type=float, default=2.0,
                    help="DISCOVER 重传间隔秒；0=只发一次")
    cl.add_argument("--retrans-max", dest="retrans_max", type=int, default=3)
    cl.add_argument("--out", default="")
    cl.add_argument("--extra", action="append", default=[])
    cl.set_defaults(func=cmd_client, msg_code=1, flags=0x8000)

    a = ap.parse_args()
    return a.func(a)


if __name__ == "__main__":
    sys.exit(main())
