#!/usr/bin/env python3
"""harness/dnsmasq/cases/probe-discover-latency.py

来源：/home/vcup/projects/loimi/.scratch/probe-timing.sh 的等价测量逻辑
（原脚本只用 `date +%H:%M:%S.%N` 打印客户端起止时间，把时延读数留给人工看；
迁移时把"发 DISCOVER → 收到 OFFER"的时延直接量出来，供 probe-timing.sh 两臂对照）。

迁移原因：原 probe-timing.sh 的读数靠人眼比对起止时间戳，且 DM 指向 .scratch 克隆；
本文件只做一件事——量单次 DISCOVER→OFFER 的毫秒数，路径由参数给出。

用法：probe-discover-latency.py <probe.py> <iface> <mac> [timeout_s]
输出：LATENCY_MS <float> / NO_REPLY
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
    probe_path, iface, mac_str = sys.argv[1], sys.argv[2], sys.argv[3]
    timeout = float(sys.argv[4]) if len(sys.argv) > 4 else 10.0
    dp = load_probe(probe_path)

    mac = bytes.fromhex(mac_str.replace(":", ""))
    xid = int.from_bytes(__import__("os").urandom(4), "big") & 0x7FFFFFFF
    extras = [
        (55, bytes([1, 3, 6, 67])),
        (93, struct.pack("!H", 0)),
    ]

    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
    s.bind((iface, 0))
    s.settimeout(0.05)

    t0 = time.monotonic()
    s.send(dp.build_packet(xid, mac, 1, extras))
    deadline = t0 + timeout
    while time.monotonic() < deadline:
        try:
            raw, a = s.recvfrom(4096)
        except socket.timeout:
            continue
        if a[2] == socket.PACKET_OUTGOING:
            continue
        r = dp.parse_reply(raw)
        if r and r["xid"] == xid and dict(r["options"]).get(53, b"\xff")[0] == 2:
            print(f"LATENCY_MS {(time.monotonic() - t0) * 1000.0:.1f}")
            print(f"OFFER yiaddr={r['yiaddr']} siaddr={r['siaddr']} file={r['file']!r}")
            s.close()
            return 0
    print("NO_REPLY")
    s.close()
    return 2


if __name__ == "__main__":
    sys.exit(main())
