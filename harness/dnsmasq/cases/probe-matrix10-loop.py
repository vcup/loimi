#!/usr/bin/env python3
"""harness/dnsmasq/cases/probe-matrix10-loop.py

来源：/home/vcup/projects/loimi/.scratch/matrix10.sh 内嵌的 heredoc 循环客户端
（原脚本把探针路径硬编码为 .scratch/dhcp-probe.py）。迁移原因同 probe-matrix9-client.py。

行为与原 heredoc 一致：N 轮 独立 xid 的 DISCOVER→(收全部 OFFER)→REQUEST，
统计单/双 OFFER、ACK、NAK 及其矛盾组合。统计键名与顺序保持原样，
以便与本记录 §5.4/§3.9 的历史输出逐行对照。

用法：probe-matrix10-loop.py <probe.py> <iface> <N>
"""
import importlib.util
import socket
import struct
import sys
import time


def load_probe(path):
    spec = importlib.util.spec_from_file_location("dp", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    probe_path, iface = sys.argv[1], sys.argv[2]
    n = int(sys.argv[3]) if len(sys.argv) > 3 else 20
    dp = load_probe(probe_path)

    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
    s.bind((iface, 0))
    s.settimeout(0.15)

    stats = {"offer1": 0, "offer2": 0, "ack": 0, "nak": 0, "contradiction": 0,
             "ack_only": 0, "nak_only": 0, "none": 0}

    for i in range(n):
        mac = bytes.fromhex("52540b0000%02x" % i)
        xid = 0x50000000 + i
        extras = [
            (55, bytes([1, 3, 6, 67])),
            (93, struct.pack("!H", 0)),
            (60, b"PXEClient:Arch:00000:UNDI:002001"),
        ]
        s.send(dp.build_packet(xid, mac, 1, extras))

        offers = {}
        t = time.time()
        while time.time() - t < 1.2:
            try:
                raw, a = s.recvfrom(4096)
            except socket.timeout:
                continue
            if a[2] == socket.PACKET_OUTGOING:
                continue
            r = dp.parse_reply(raw)
            if r and r["xid"] == xid and dict(r["options"]).get(53, b"\xff")[0] == 2:
                offers[r["yiaddr"]] = socket.inet_ntoa(dict(r["options"]).get(54, b"\0\0\0\0"))
        if len(offers) == 1:
            stats["offer1"] += 1
        elif len(offers) >= 2:
            stats["offer2"] += 1
        if not offers:
            stats["none"] += 1
            continue

        pick = list(offers)[0]
        sid = offers[pick]
        s.send(dp.build_packet(
            xid, mac, 3,
            extras + [(50, socket.inet_aton(pick)), (54, socket.inet_aton(sid))],
            requested_ip=pick,
        ))

        resp = []
        t = time.time()
        while time.time() - t < 1.2:
            try:
                raw, a = s.recvfrom(4096)
            except socket.timeout:
                continue
            if a[2] == socket.PACKET_OUTGOING:
                continue
            r = dp.parse_reply(raw)
            if r and r["xid"] == xid and dict(r["options"]).get(53, b"\xff")[0] in (5, 6):
                resp.append(dict(r["options"]).get(53, b"\0")[0])

        ack = 5 in resp
        nak = 6 in resp
        if ack:
            stats["ack"] += 1
        if nak:
            stats["nak"] += 1
        if ack and nak:
            stats["contradiction"] += 1
        elif ack:
            stats["ack_only"] += 1
        elif nak:
            stats["nak_only"] += 1

    print(f"runs={n}")
    for k, v in stats.items():
        print(f"  {k:15s} {v:4d}  {100.0 * v / n:5.1f}%")
    return 0


if __name__ == "__main__":
    sys.exit(main())
