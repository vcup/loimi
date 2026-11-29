#!/usr/bin/env python3
"""cases/lease-ttl-query.py

最小 DNS A 记录查询器（标准库），用于观察 --dhcp-ttl 对"租约派生名字"应答 TTL 的影响。
打印一行：TTL=<秒> ADDR=<ip>，或 FAILED <原因>。

用法：lease-ttl-query.py <server> <qname>
"""

import socket
import struct
import sys


def query(server, name):
    hdr = b"\x12\x34" + b"\x01\x00" + struct.pack("!HHHH", 1, 0, 0, 0)
    qn = b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\0"
    pkt = hdr + qn + struct.pack("!HH", 1, 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(3)
    s.sendto(pkt, (server, 53))
    data, _ = s.recvfrom(4096)
    an = struct.unpack("!H", data[6:8])[0]
    i = 12
    while data[i] != 0:
        i += data[i] + 1
    i += 5
    out = []
    for _ in range(an):
        if data[i] & 0xC0 == 0xC0:
            i += 2
        else:
            while data[i] != 0:
                i += data[i] + 1
            i += 1
        typ, _cls, ttl, rdlen = struct.unpack("!HHIH", data[i:i + 10])
        i += 10
        rdata = data[i:i + rdlen]
        i += rdlen
        out.append((typ, ttl, socket.inet_ntoa(rdata) if typ == 1 else rdata.hex()))
    return out


def main():
    server, name = sys.argv[1], sys.argv[2]
    try:
        recs = query(server, name)
    except Exception as exc:  # noqa: BLE001 - 环境错误按一行输出
        print("FAILED %s" % exc)
        return 1
    if not recs:
        print("TTL=- ADDR=- (no answer)")
        return 1
    typ, ttl, rdata = recs[0]
    print("TTL=%d ADDR=%s TYPE=%d" % (ttl, rdata, typ))
    return 0


if __name__ == "__main__":
    sys.exit(main())
