#!/usr/bin/env python3
"""harness/dnsmasq/cases/probe-matrix9-client.py

来源：/home/vcup/projects/loimi/.scratch/matrix9.sh 内嵌的 heredoc 客户端
（原脚本把探针路径硬编码为 .scratch/dhcp-probe.py）。迁移原因：内嵌 heredoc 无法参数化
探针路径，也无法在仓库外复用；拆成独立文件后由 matrix9.sh 传入探针与接口。

行为与原 heredoc 一致：发一条 DISCOVER，收集**所有** OFFER（含各自 option 54），
再按 RFC 2131 用第一个 OFFER 的 yiaddr + server-id 发 REQUEST，报告 ACK/NAK。

用法：probe-matrix9-client.py <probe.py> <iface>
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
    dp = load_probe(probe_path)

    mac = bytes.fromhex("5254000a0001")
    xid = 0x11223344
    extras = [
        (55, bytes([1, 3, 6, 67])),
        (93, struct.pack("!H", 0)),
        (60, b"PXEClient:Arch:00000:UNDI:002001"),
    ]
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
    s.bind((iface, 0))
    s.settimeout(0.2)
    s.send(dp.build_packet(xid, mac, 1, extras))

    offers = {}
    t = time.time()
    while time.time() - t < 3:
        try:
            raw, a = s.recvfrom(4096)
        except socket.timeout:
            continue
        if a[2] == socket.PACKET_OUTGOING:
            continue
        r = dp.parse_reply(raw)
        if r and r["xid"] == xid:
            mt = dict(r["options"]).get(53, b"\xff")[0]
            if mt == 2:
                sid = dict(r["options"]).get(54, b"")
                offers[r["yiaddr"]] = socket.inet_ntoa(sid)

    print("OFFERs seen:", offers)
    if not offers:
        return 1
    pick = list(offers)[0]
    sid = offers[pick]
    print(f"\nclient picks yiaddr={pick} server-id={sid} (RFC2131: the ONLY decider)")
    req = dp.build_packet(
        xid, mac, 3,
        extras + [(50, socket.inet_aton(pick)), (54, socket.inet_aton(sid))],
        requested_ip=pick,
    )
    s.send(req)
    print("sent REQUEST")

    t = time.time()
    got = []
    while time.time() - t < 3:
        try:
            raw, a = s.recvfrom(4096)
        except socket.timeout:
            continue
        if a[2] == socket.PACKET_OUTGOING:
            continue
        r = dp.parse_reply(raw)
        if r and r["xid"] == xid:
            mt = dict(r["options"]).get(53, b"\xff")[0]
            if mt in (5, 6):
                got.append(
                    ("ACK" if mt == 5 else "NAK", r["yiaddr"],
                     socket.inet_ntoa(dict(r["options"]).get(54, b"\0\0\0\0")))
                )
    print("responses to REQUEST:", got or "NONE")
    return 0


if __name__ == "__main__":
    sys.exit(main())
