#!/usr/bin/env python3
"""harness/dnsmasq/cases/dhcpv6/11-oro-matrix.py

来源：/home/vcup/projects/loimi/.scratch/dhcpv6-experiment/11-oro-matrix.py（实验记录期脚本）。
迁移原因：本文件本身不含克隆路径，但原调用链假定固定工作目录 /tmp/vp/v6 与
/tmp/vp/dnsmasq 的副本产物。现在路径与产物目录全部由 10-oro-matrix.sh 决定，本文件
不再假设任何固定目录。逻辑未改：报文构造、用例 A–E、字段打印与判据照搬。

DHCPv6 ORO discrimination matrix (stdlib only; no scapy).

Builds INFORMATION-REQUEST / SOLICIT messages by hand and prints the option
codes dnsmasq actually returns. Run via 10-oro-matrix.sh, which supplies the
veth pair, the addresses and the running dnsmasq.
"""
import socket, struct

OPT_CLIENTID, OPT_ORO, OPT_ELAPSED = 1, 6, 8
INFO_REQUEST, SOLICIT = 11, 1
CID = b'\x00\x03\x00\x01\x02\x00\x00\x00\x00\xaa'


def opt(code, data):
    return struct.pack('!HH', code, len(data)) + data


def parse(buf):
    out, i = [], 0
    while i + 4 <= len(buf):
        code, ln = struct.unpack('!HH', buf[i:i + 4])
        out.append((code, buf[i + 4:i + 4 + ln]))
        i += 4 + ln
    return out


def build(xid, mtype, oro):
    body = opt(OPT_CLIENTID, CID) + opt(OPT_ELAPSED, b'\x00\x00')
    if oro is not None:
        body += opt(OPT_ORO, b''.join(struct.pack('!H', c) for c in oro))
    return bytes([mtype]) + struct.pack('!I', xid)[1:] + body


NAMES = {1: 'clientid', 2: 'serverid', 6: 'oro', 23: 'dns-server',
         24: 'domain-search', 32: 'refresh-time', 59: 'bootfile-url',
         60: 'bootfile-param', 61: 'client-arch', 62: 'nii'}


def probe(label, mtype, oro, timeout=5.0):
    s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    s.bind(('::', 546))
    s.settimeout(timeout)
    xid = 0x2B3C4D
    pkt = build(xid, mtype, oro)
    s.sendto(pkt, ('ff02::1:2', 547, 0, 2))       # All_DHCP_Relay_Agents_and_Servers
    print(f"\n### {label}")
    print(f"  IN : msgtype={mtype} xid=0x{xid:06x} "
          f"ORO={oro if oro is not None else 'ABSENT'} wirelen={len(pkt)}")
    try:
        d, a = s.recvfrom(8192)
    except Exception as e:
        print(f"  OUT: NO REPLY ({e})")
        s.close()
        return
    opts = parse(d[4:])
    print(f"  OUT: msgtype={d[0]} len={len(d)} from={a[0]}")
    for c, v in opts:
        print(f"       {c:3d} {NAMES.get(c, 'code%d' % c):16s} len={len(v):3d} {v!r}")
    present = {c for c, _ in opts}
    print("  RFC5970 present: " +
          " ".join(f"{n}={n in present}" for n in (59, 60, 61, 62)))
    s.close()


if __name__ == '__main__':
    probe("A. ORO=[59,60,61,62]  (all requested)", INFO_REQUEST, [59, 60, 61, 62])
    probe("B. ORO=[23] only      (none requested)", INFO_REQUEST, [23])
    probe("C. ORO ABSENT", INFO_REQUEST, None)
    probe("D. ORO=[61,62] only", INFO_REQUEST, [61, 62])
    probe("E. SOLICIT ORO=[59]", SOLICIT, [59])
