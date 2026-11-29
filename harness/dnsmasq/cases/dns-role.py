#!/usr/bin/env python3
"""cases/dns-role.py — dnsmasq DNS 角色报文级用例（任务 D）。

覆盖：
  D1  UDP 与 TCP 查询的基本路径（同一名字、两种运输、缓存共享）
  D2  缓存命中与 TTL 递减（同一实例内两次查询，第二次少一次上游请求）
  D3  负答缓存：带 SOA 的 NXDOMAIN（默认缓存）；不带 SOA（默认不缓存）；
      --neg-ttl 强制缓存无 SOA 的负答
  D4  --no-negcache：关闭负缓存 → 每次都问上游
  D5  --use-stale-cache：TTL 过期后仍回答，且**回复 TTL=0**（对照 DNS 设计 §1.6 F19）
  D6  --local-ttl 默认 0 / --local-ttl=N / --local-ttl=0 对本地名（host-record）的影响
  D7  --localise-queries：按查询目的地址所在 IPv4 子网裁剪本地名答案
  D8  --stop-dns-rebind 的拒绝形态（空答案 + 保留 rcode）与 --rebind-domain-ok 例外
  D9  --auth-zone 的权威应答与 AXFR 条件（未配 sec-servers/peers 时拒绝）
  D10 0x20 编码：--do-0x20-encode 后上游收到的名字大小写被随机化；
      上游回原样 → 接受；上游回不同大小写 → 丢弃并记 "Case mismatch" 警告
  D11 EDNS0 --add-mac / --add-subnet 的上游可见改写（读上游实际收到的字节）
  D12 --max-tcp-connections 满槽行为
  D13 --dns-forward-max 满额行为

用法：python3 cases/dns-role.py [--bin PATH]
输出：CASE_BEGIN / OBS / CHECK / CASE_RESULT。
产物：${V6_ARTIFACTS:-/tmp/dnsmasq-v6}-dns/<ts>/。

证据边界：上游是本文件内的合成 fixture，不是真实 DNS；不构成 RFC 合规判定
（harness/dnsmasq/README.md §0）。0x20 的"随机化"只观察本次抽样的位图。
"""

import importlib.util
import json
import os
import socket
import struct
import subprocess
import sys
import time

_HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("v6lib", os.path.join(_HERE, "v6-lib.py"))
v6 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v6)

LISTEN = "127.0.0.1"


def main():
    v6.reexec_in_userns()
    binp = v6.BIN_DEFAULT
    args = sys.argv[1:]
    if "--bin" in args:
        binp = args[args.index("--bin") + 1]
    adir = v6.artifacts_dir("dns")
    case = v6.Case("dns-role", binp)
    obs = {}

    # 让 loopback 可用：默认 netns 里 lo 通常是 up，但 userns 内新建的 netns 要显式拉起
    v6.up("lo")

    # ---------------------------------------------------------------- 上游 fixture
    # 每个用例一个独立端口，避免上一用例的 socket 影响。
    def start_upstream(handler=None, port=None, tcp=True):
        p = port or v6.free_port()
        up = v6.Upstream(port=p, handler=handler, tcp=tcp)
        return up, p

    def dnsmasq(conf_body, tag, upstream_port, extra_opts=None, wait=True):
        conf = "port=0\nno-resolv\nlisten-address=%s\nbind-interfaces\n" % LISTEN
        conf += "server=127.0.0.1#%d\n" % upstream_port
        conf += "log-queries\nlog-facility=-\n"
        conf += conf_body
        return v6.start_dnsmasq(binp, conf, adir, tag,
                                extra=list(extra_opts or []),
                                wait_pattern=r"started, version" if wait else None)

    client = v6.DnsClient(LISTEN, 0)

    # ---------------------------------------------------------------- D1 UDP vs TCP
    case.begin("D1-UDP-AND-TCP")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5353
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d1", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5353)
        r_udp = c.q("udp.example", "A", qid=0x1001, edns={})
        r_tcp, err = c.qtcp("tcp.example", "A", qid=0x1002, edns={})
        # 同名再跑一遍 TCP（应命中缓存，不再问上游）
        r_tcp2, _ = c.qtcp("udp.example", "A", qid=0x1003, edns={})
        v6.jline(D1_udp=(r_udp["rcode_name"] if r_udp else "-"),
                 D1_tcp=(r_tcp["rcode_name"] if err is None and r_tcp else "err:%s" % err),
                 D1_udp_addrs=v6.answer_addrs(r_udp) if r_udp else None,
                 D1_tcp_addrs=v6.answer_addrs(r_tcp) if r_tcp else None)
        obs["D1"] = {"udp": r_udp and {"rcode": r_udp["rcode_name"],
                                       "addrs": v6.answer_addrs(r_udp),
                                       "ttl": v6.ttl_of(r_udp)},
                     "tcp": r_tcp and {"rcode": r_tcp["rcode_name"],
                                       "addrs": v6.answer_addrs(r_tcp),
                                       "ttl": v6.ttl_of(r_tcp)},
                     "upstream_transports": [t for t, _, _ in up.queries],
                     "upstream_names": up.names_seen()}
        case.check("D1-UDP-AND-TCP", "udp_noerror", "NOERROR",
                   r_udp["rcode_name"] if r_udp else "-")
        case.check("D1-UDP-AND-TCP", "udp_answer_192_0_2_10", ["192.0.2.10"],
                   v6.answer_addrs(r_udp) if r_udp else None)
        case.check("D1-UDP-AND-TCP", "tcp_ok", True, r_tcp is not None and err is None)
        case.check("D1-UDP-AND-TCP", "tcp_answer_same_as_udp", ["192.0.2.10"],
                   v6.answer_addrs(r_tcp) if r_tcp else None)
        case.check("D1-UDP-AND-TCP", "udp_forwarded_over_udp", "udp",
                   up.queries[0][0] if up.queries else "-")
        case.check("D1-UDP-AND-TCP", "tcp_forwarded_over_tcp", "tcp",
                   up.queries[1][0] if len(up.queries) > 1 else "-")
        case.check("D1-UDP-AND-TCP", "tcp_answer_from_cache", 2, len(up.queries))
        case.check("D1-UDP-AND-TCP", "tcp_reply_has_ra", True,
                   bool(r_tcp and r_tcp["ra"]))
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D2 缓存 + TTL
    case.begin("D2-CACHE-TTL-DECREMENT")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5354
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d2", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5354)
        t0 = time.time()
        r1 = c.q("cache.example", "A", qid=0x2001, edns={})
        n1 = len(up.queries)
        time.sleep(3.2)
        r2 = c.q("cache.example", "A", qid=0x2002, edns={})
        n2 = len(up.queries)
        r3 = c.q("other.example", "A", qid=0x2003, edns={})
        n3 = len(up.queries)
        ttl1 = v6.ttl_of(r1) if r1 else None
        ttl2 = v6.ttl_of(r2) if r2 else None
        v6.jline(D2_ttl_first=ttl1, D2_ttl_after_3s=ttl2,
                 D2_upstream_calls_after_first=n1, D2_after_second=n2, D2_after_other=n3)
        obs["D2"] = {"ttl1": ttl1, "ttl2": ttl2,
                     "upstream_calls": [n1, n2, n3],
                     "log": [l for l in d.log().splitlines() if "cached" in l][:6]}
        case.check("D2-CACHE-TTL-DECREMENT", "first_ttl_is_rr_ttl", 300, ttl1)
        case.check("D2-CACHE-TTL-DECREMENT", "second_is_cached", 1, n2)
        case.check("D2-CACHE-TTL-DECREMENT", "ttl_decrements", True,
                   ttl2 is not None and ttl2 < ttl1)
        case.check("D2-CACHE-TTL-DECREMENT", "ttl_decrement_near_elapsed", True,
                   ttl2 is not None and abs((ttl1 - ttl2) - 3) <= 1)
        case.check("D2-CACHE-TTL-DECREMENT", "cache_not_global", 2, n3)
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D3 负答
    # 三个变体各自独立的上游，避免负缓存互相干扰。
    def neg_variant(tag, handler, conf_extra="", port=5355):
        up, up_port = start_upstream(handler=handler)
        d = v6.start_dnsmasq(binp, """port=%d
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
log-queries
log-facility=-
%s
""" % (port, up_port, conf_extra), adir, tag, wait_pattern=r"started, version")
        try:
            time.sleep(0.4)
            c = v6.DnsClient(LISTEN, port)
            r1 = c.q("neg.example", "A", qid=0x3001, edns={})
            n1 = len(up.queries)
            r2 = c.q("neg.example", "A", qid=0x3002, edns={})
            n2 = len(up.queries)
            # 再问一个不同 qtype：NODATA 只绑定 qtype，NXDOMAIN 可复用
            r3 = c.q("neg.example", "AAAA", qid=0x3003, edns={})
            n3 = len(up.queries)
            return up, d, {"r1": r1, "r2": r2, "r3": r3, "n": [n1, n2, n3]}
        finally:
            d.stop()
            up.stop()

    # D3a NXDOMAIN 带 SOA：负缓存寿命取 min(SOA TTL, SOA MINIMUM)。
    # 用 TTL=300 / MINIMUM=2 区分二者：若寿命是 300，3 秒后仍应命中缓存。
    case.begin("D3-NEGCACHE-WITH-SOA")
    up, up_port = start_upstream(handler=lambda data, parsed, t:
                                 v6.nxdomain_reply(parsed, ttl=300, minimum=2))
    d = v6.start_dnsmasq(binp, """port=5355
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d3a", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5355)
        r1 = c.q("neg.example", "A", qid=0x3001, edns={})
        n1 = len(up.queries)
        time.sleep(0.6)
        r2 = c.q("neg.example", "A", qid=0x3002, edns={})
        n2 = len(up.queries)
        r3 = c.q("neg.example", "AAAA", qid=0x3003, edns={})
        n3 = len(up.queries)
        time.sleep(3.0)
        r4 = c.q("neg.example", "A", qid=0x3004, edns={})
        n4 = len(up.queries)
        soa1 = r1["authority"][0] if r1 and r1["authority"] else None
        soa2 = r2["authority"][0] if r2 and r2["authority"] else None
        v6.jline(D3a="soa_ttl=%s replay_soa_ttl=%s upstream_calls=%s" % (
            soa1["ttl"] if soa1 else None, soa2["ttl"] if soa2 else None,
            [n1, n2, n3, n4]))
        obs["D3a"] = {"rcode1": r1["rcode_name"] if r1 else None,
                      "rcode2": r2["rcode_name"] if r2 else None,
                      "soa_ttl": soa1["ttl"] if soa1 else None,
                      "soa_minimum": soa1["value"]["minimum"] if soa1 else None,
                      "replay_soa_ttl": soa2["ttl"] if soa2 else None,
                      "upstream_calls": [n1, n2, n3, n4]}
        case.check("D3-NEGCACHE-WITH-SOA", "rcode_nxdomain", "NXDOMAIN",
                   r1["rcode_name"] if r1 else "-")
        case.check("D3-NEGCACHE-WITH-SOA", "soa_in_authority", 1,
                   r1["nscount"] if r1 else -1)
        case.check("D3-NEGCACHE-WITH-SOA", "soa_rr_ttl_passed_through", 300,
                   soa1["ttl"] if soa1 else None)
        case.check("D3-NEGCACHE-WITH-SOA", "neg_answer_cached", 1, n2)
        case.check("D3-NEGCACHE-WITH-SOA", "replay_rcode_nxdomain", "NXDOMAIN",
                   r2["rcode_name"] if r2 else "-")
        case.check("D3-NEGCACHE-WITH-SOA", "replay_has_soa", True,
                   bool(r2 and r2["nscount"] >= 1))
        # SOA 自身作为 RR 缓存（TTL=300），0.6s 内回放可能仍是 300；只要求不增大
        case.check("D3-NEGCACHE-WITH-SOA", "replay_soa_ttl_not_increased", True,
                   soa2 is not None and soa2["ttl"] <= soa1["ttl"])
        # 负缓存寿命 = MINIMUM(2)，不是 SOA TTL(300)：3 秒后必须重查上游
        case.check("D3-NEGCACHE-WITH-SOA", "lifetime_from_soa_minimum_not_rr_ttl", True,
                   n4 > n3)
        case.check("D3-NEGCACHE-WITH-SOA", "nxdomain_reused_for_other_qtype", 1, n3)
    finally:
        d.stop()
        up.stop()

    # D3b NXDOMAIN 不带 SOA
    case.begin("D3-NEGCACHE-WITHOUT-SOA")
    up, d, res = neg_variant("d3b", lambda data, parsed, t: v6.nxdomain_reply(parsed, soa=False))
    v6.jline(D3b="upstream_calls=%s" % (res["n"],))
    obs["D3b"] = {"upstream_calls": res["n"],
                  "rcode": res["r1"]["rcode_name"] if res["r1"] else None}
    case.check("D3-NEGCACHE-WITHOUT-SOA", "no_soa_in_reply", 0,
               res["r1"]["nscount"] if res["r1"] else -1)
    case.check("D3-NEGCACHE-WITHOUT-SOA", "not_cached_by_default", 2, res["n"][1])

    # D3c 无 SOA + --neg-ttl
    case.begin("D3-NEGCACHE-NEG-TTL")
    up, d, res = neg_variant("d3c", lambda data, parsed, t: v6.nxdomain_reply(parsed, soa=False),
                             conf_extra="neg-ttl=45")
    v6.jline(D3c="upstream_calls=%s" % (res["n"],))
    obs["D3c"] = {"upstream_calls": res["n"]}
    case.check("D3-NEGCACHE-NEG-TTL", "cached_with_neg_ttl", 1, res["n"][1])

    # ---------------------------------------------------------------- D4 --no-negcache
    case.begin("D4-NO-NEGCACHE")
    up, d, res = neg_variant("d4", lambda data, parsed, t: v6.nxdomain_reply(parsed), conf_extra="no-negcache")
    v6.jline(D4="upstream_calls=%s" % (res["n"],))
    obs["D4"] = {"upstream_calls": res["n"]}
    case.check("D4-NO-NEGCACHE", "always_forwarded", True,
               res["n"][1] > res["n"][0] and res["n"][2] > res["n"][1])

    # ---------------------------------------------------------------- D5 stale
    case.begin("D5-USE-STALE-CACHE")
    st = {"n": 0}

    def stale_handler(data, parsed, transport):
        st["n"] += 1
        if st["n"] == 1:
            # 第一次：TTL=2 的正答
            q = parsed["questions"][0]
            return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "192.0.2.10", ttl=2)])
        # 之后的刷新：不回包（模拟上游挂掉）
        return None

    up, up_port = start_upstream(handler=stale_handler)
    d = v6.start_dnsmasq(binp, """port=5356
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
use-stale-cache=3600
log-queries
log-facility=-
""" % up_port, adir, "d5", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5356)
        r1 = c.q("stale.example", "A", qid=0x5001, edns={}, timeout=3)
        time.sleep(3.5)     # 让 TTL=2 过期
        r2 = c.q("stale.example", "A", qid=0x5002, edns={}, timeout=3)
        v6.jline(D5="first_ttl=%s stale_ttl=%s stale_rcode=%s upstream_calls=%d" % (
            v6.ttl_of(r1) if r1 else None,
            v6.ttl_of(r2) if r2 else None,
            r2["rcode_name"] if r2 else "-", st["n"]))
        obs["D5"] = {"first_ttl": v6.ttl_of(r1) if r1 else None,
                     "stale_ttl": v6.ttl_of(r2) if r2 else None,
                     "stale_rcode": r2["rcode_name"] if r2 else None,
                     "stale_addrs": v6.answer_addrs(r2) if r2 else None,
                     "ede": r2["ede"] if r2 else None,
                     "upstream_calls": st["n"],
                     "log": [l for l in d.log().splitlines() if "stale" in l][:4]}
        case.check("D5-USE-STALE-CACHE", "stale_answer_returned", True, r2 is not None)
        case.check("D5-USE-STALE-CACHE", "stale_answer_has_original_data", ["192.0.2.10"],
                   v6.answer_addrs(r2) if r2 else None)
        # 参考实现对过期条目回 TTL=0（DNS 设计 §1.6 F19 记录的差异点）
        case.check("D5-USE-STALE-CACHE", "stale_reply_ttl_is_zero", 0,
                   v6.ttl_of(r2) if r2 else None)
        case.check("D5-USE-STALE-CACHE", "stale_triggers_refresh", True, st["n"] >= 2)
    finally:
        d.stop()
        up.stop()

    # 对照：不开 use-stale-cache 时过期后不上游就失败
    st2 = {"n": 0}

    def stale_handler2(data, parsed, transport):
        st2["n"] += 1
        if st2["n"] == 1:
            q = parsed["questions"][0]
            return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "192.0.2.10", ttl=2)])
        return None

    up, up_port = start_upstream(handler=stale_handler2)
    d = v6.start_dnsmasq(binp, """port=5357
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d5b", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5357)
        c.q("stale2.example", "A", qid=0x5003, edns={}, timeout=3)
        time.sleep(3.5)
        r2 = c.q("stale2.example", "A", qid=0x5004, edns={}, timeout=2)
        obs["D5b"] = {"expired_no_stale": r2 and r2["rcode_name"]}
        case.check("D5-USE-STALE-CACHE", "no_stale_without_option", True,
                   r2 is None or r2["rcode_name"] != "NOERROR")
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D6 local-ttl
    for lopt, expect in (("", 0), ("local-ttl=77", 77), ("local-ttl=0", 0)):
        tag = "d6-" + (lopt.replace("=", "") or "default")
        case.begin("D6-LOCAL-TTL")
        up, up_port = start_upstream()
        d = v6.start_dnsmasq(binp, """port=5358
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
host-record=local.example,192.0.2.50
log-queries
log-facility=-
%s
""" % (up_port, lopt), adir, tag, wait_pattern=r"started, version")
        try:
            time.sleep(0.4)
            c = v6.DnsClient(LISTEN, 5358)
            r = c.q("local.example", "A", qid=0x6000, edns={})
            got = v6.ttl_of(r) if r else None
            v6.jline(D6=tag, ttl=got)
            obs[tag] = {"ttl": got, "addrs": v6.answer_addrs(r) if r else None}
            case.check("D6-LOCAL-TTL", tag + "_ttl", expect, got)
            case.check("D6-LOCAL-TTL", tag + "_answers_local_record", ["192.0.2.50"],
                       v6.answer_addrs(r) if r else None)
            case.check("D6-LOCAL-TTL", tag + "_no_upstream", 0, len(up.queries))
        finally:
            d.stop()
            up.stop()

    # ---------------------------------------------------------------- D7 localise-queries
    # 需要同一个名字有两个 A（两条 host-record 行；一条 host-record 里写两个地址
    # 只保留最后一个 —— 实测踩过），并且查询要发往**不同**监听地址。
    case.begin("D7-LOCALISE-QUERIES")
    v6.run(["ip", "addr", "add", "10.10.0.1/24", "dev", "lo"])
    v6.run(["ip", "addr", "add", "10.20.0.1/24", "dev", "lo"])
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5379
no-resolv
listen-address=10.10.0.1,10.20.0.1
bind-interfaces
server=127.0.0.1#%d
host-record=multi.example,10.10.0.5
host-record=multi.example,10.20.0.5
localise-queries
log-queries
log-facility=-
""" % up_port, adir, "d7", wait_pattern=r"started, version")
    try:
        time.sleep(0.5)
        r1 = v6.DnsClient("10.10.0.1", 5379).q("multi.example", "A", qid=0x7001, edns={})
        r2 = v6.DnsClient("10.20.0.1", 5379).q("multi.example", "A", qid=0x7002, edns={})
        a1 = sorted(v6.answer_addrs(r1) or [])
        a2 = sorted(v6.answer_addrs(r2) or [])
        v6.jline(D7="from10.10=%s from10.20=%s" % (a1, a2))
        obs["D7"] = {"from_10_10": a1, "from_10_20": a2}
        case.check("D7-LOCALISE-QUERIES", "from_own_subnet_only_10_10", ["10.10.0.5"], a1)
        case.check("D7-LOCALISE-QUERIES", "from_own_subnet_only_10_20", ["10.20.0.5"], a2)
    finally:
        d.stop()
        up.stop()
    # 对照：去掉 localise-queries 后两个地址都返回
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5379
no-resolv
listen-address=10.10.0.1,10.20.0.1
bind-interfaces
server=127.0.0.1#%d
host-record=multi.example,10.10.0.5
host-record=multi.example,10.20.0.5
log-queries
log-facility=-
""" % up_port, adir, "d7b", wait_pattern=r"started, version")
    try:
        time.sleep(0.5)
        r1 = v6.DnsClient("10.10.0.1", 5379).q("multi.example", "A", qid=0x7003, edns={})
        got = sorted(v6.answer_addrs(r1) or [])
        obs["D7b"] = {"from_10_10_without_localise": got}
        case.check("D7-LOCALISE-QUERIES", "without_option_both_addrs", 2, len(got))
    finally:
        d.stop()
        up.stop()
    v6.run(["ip", "addr", "del", "10.10.0.1/24", "dev", "lo"], check=False)
    v6.run(["ip", "addr", "del", "10.20.0.1/24", "dev", "lo"], check=False)

    # ---------------------------------------------------------------- D8 rebind
    case.begin("D8-STOP-DNS-REBIND")
    up, up_port = start_upstream()

    def rebind_handler(data, parsed, transport):
        # 上游对 private.example 返回私网地址（触发 rebind 保护）
        q = parsed["questions"][0]
        if q["name"].startswith("rebind-ok"):
            return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "192.168.1.5", ttl=60)])
        if q["name"].startswith("private"):
            return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "10.0.0.5", ttl=60)])
        # 注意：192.0.2.0/24 在 dnsmasq 的 private_net() 名单里（rfc1035.c:422），
        # 用它做"公网"地址会被 rebind 保护一起拦掉。这里用真正的公网地址。
        return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "93.184.216.34", ttl=60)])

    up.handler = rebind_handler
    d = v6.start_dnsmasq(binp, """port=5360
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
stop-dns-rebind
rebind-domain-ok=/rebind-ok.example/
log-queries
log-facility=-
""" % up_port, adir, "d8", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5360)
        r_pub = c.q("public.example", "A", qid=0x8001, edns={})
        r_priv = c.q("private.example", "A", qid=0x8002, edns={})
        r_ok = c.q("rebind-ok.example", "A", qid=0x8003, edns={})
        v6.jline(D8="pub=%s(%s) priv=%s(%s) ok=%s(%s)" % (
            r_pub["rcode_name"] if r_pub else "-", v6.answer_addrs(r_pub) if r_pub else None,
            r_priv["rcode_name"] if r_priv else "-",
            v6.answer_addrs(r_priv) if r_priv else None,
            r_ok["rcode_name"] if r_ok else "-", v6.answer_addrs(r_ok) if r_ok else None))
        obs["D8"] = {"public": {"rcode": r_pub["rcode_name"] if r_pub else None,
                                "addrs": v6.answer_addrs(r_pub) if r_pub else None},
                     "private": {"rcode": r_priv["rcode_name"] if r_priv else None,
                                 "addrs": v6.answer_addrs(r_priv) if r_priv else None,
                                 "ede": r_priv["ede"] if r_priv else None,
                                 "ancount": r_priv["ancount"] if r_priv else None},
                     "rebind_ok": {"rcode": r_ok["rcode_name"] if r_ok else None,
                                   "addrs": v6.answer_addrs(r_ok) if r_ok else None}}
        case.check("D8-STOP-DNS-REBIND", "public_name_answered", ["93.184.216.34"],
                   v6.answer_addrs(r_pub) if r_pub else None)
        # 参考实现：清空三个 section、**保留原 rcode**（NOERROR），并置 EDE 15
        case.check("D8-STOP-DNS-REBIND", "rebind_answer_stripped", 0,
                   len(v6.answer_addrs(r_priv) or []) if r_priv else -1)
        case.check("D8-STOP-DNS-REBIND", "rebind_rcode_kept_noerror", "NOERROR",
                   r_priv["rcode_name"] if r_priv else "-")
        case.check("D8-STOP-DNS-REBIND", "rebind_not_refused", True,
                   bool(r_priv) and r_priv["rcode_name"] != "REFUSED")
        # EDE 只在客户端带 OPT 时出现 —— 本条查询带了 OPT
        case.check("D8-STOP-DNS-REBIND", "rebind_ede_15_with_opt", 15,
                   r_priv["ede"][0]["code"] if r_priv and r_priv["ede"] else -1)
        case.check("D8-STOP-DNS-REBIND", "rebind_domain_ok_exception", ["192.168.1.5"],
                   v6.answer_addrs(r_ok) if r_ok else None)
        # 无 OPT 的客户端不应收到 EDE
        pkt = v6.build_query("private.example", "A", qid=0x8004, edns=None)
        raw = v6.udp_query(LISTEN, 5360, pkt)
        r_noopt = v6.parse_dns(raw) if raw else None
        case.check("D8-STOP-DNS-REBIND", "no_ede_without_opt", [], 
                   r_noopt["ede"] if r_noopt else "no-reply")
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D9 auth-zone
    case.begin("D9-AUTH-ZONE")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5361
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
auth-server=ns1.auth.example,127.0.0.1
auth-zone=auth.example,127.0.0.0/8
host-record=www.auth.example,127.0.0.9
log-queries
log-facility=-
""" % up_port, adir, "d9", wait_pattern=r"started, version")
    try:
        time.sleep(0.5)
        c = v6.DnsClient(LISTEN, 5361)
        r_soa = c.q("auth.example", "SOA", qid=0x9001, edns={})
        r_a = c.q("www.auth.example", "A", qid=0x9002, edns={})
        r_nx = c.q("nope.auth.example", "A", qid=0x9003, edns={})
        # AXFR：未配置 --auth-sec-servers/--auth-peer，应"记日志、不应答"
        axfr = v6.build_query("auth.example", "AXFR", qid=0x9004, edns=None)
        raw = v6.udp_query(LISTEN, 5361, axfr, timeout=3)
        axfr_tcp, _, axfr_err = v6.tcp_query(LISTEN, 5361, axfr, timeout=3)
        v6.jline(D9="soa=%s aa=%s a=%s nx=%s nx_aa=%s axfr_udp=%s axfr_tcp=%s" % (
            r_soa["rcode_name"] if r_soa else "-", r_soa["aa"] if r_soa else "-",
            v6.answer_addrs(r_a) if r_a else None,
            r_nx["rcode_name"] if r_nx else "-", r_nx["aa"] if r_nx else "-",
            "reply" if raw else "none", "reply" if axfr_tcp else axfr_err))
        obs["D9"] = {"soa": r_soa and {"rcode": r_soa["rcode_name"], "aa": r_soa["aa"],
                                       "ancount": r_soa["ancount"],
                                       "nscount": r_soa["nscount"]},
                     "www": {"addrs": v6.answer_addrs(r_a) if r_a else None,
                             "aa": r_a["aa"] if r_a else None},
                     "nx": {"rcode": r_nx["rcode_name"] if r_nx else None,
                            "aa": r_nx["aa"] if r_nx else None},
                     "axfr_udp_reply": bool(raw),
                     "axfr_tcp_reply": bool(axfr_tcp),
                     "axfr_tcp_err": axfr_err,
                     "log": [l for l in d.log().splitlines()
                             if "zone transfer" in l][:4]}
        case.check("D9-AUTH-ZONE", "soa_answered_with_aa", True,
                   bool(r_soa and r_soa["aa"] and r_soa["ancount"] >= 1))
        case.check("D9-AUTH-ZONE", "host_record_answered_with_aa", ["127.0.0.9"],
                   v6.answer_addrs(r_a) if r_a else None)
        case.check("D9-AUTH-ZONE", "nxdomain_aa", True, bool(r_nx and r_nx["aa"]))
        # 源码 rfc1035.c 的 answer_auth 在 AXFR 未授权时 return 0，随后 forward.c 落回
        # **普通转发路径**，所以客户端拿到的不是"无应答"，而是上游对该 AXFR 的回答
        # （本例上游回落 NODATA）。日志里有 "ignoring zone transfer request"。
        case.check("D9-AUTH-ZONE", "axfr_not_answered_authoritatively", 0,
                   len(v6.answer_addrs(v6.parse_dns(axfr_tcp))) if axfr_tcp else 0)
        case.check("D9-AUTH-ZONE", "axfr_fell_through_to_forwarder", True,
                   bool(axfr_tcp) and "auth.example" in up.names_seen())
        case.check("D9-AUTH-ZONE", "axfr_logged_ignoring", True,
                   "ignoring zone transfer request" in d.log())
    finally:
        d.stop()
        up.stop()
    # 配了 --auth-peer 后 AXFR 应被受理
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5362
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
auth-server=ns1.auth.example,127.0.0.1
auth-zone=auth.example,127.0.0.0/8
auth-peer=127.0.0.1
host-record=www.auth.example,127.0.0.9
log-queries
log-facility=-
""" % up_port, adir, "d9b", wait_pattern=r"started, version")
    try:
        time.sleep(0.5)
        axfr = v6.build_query("auth.example", "AXFR", qid=0x9005, edns=None)
        axfr_tcp, _, err = v6.tcp_query(LISTEN, 5362, axfr, timeout=4)
        parsed = v6.parse_dns(axfr_tcp) if axfr_tcp else None
        v6.jline(D9b="axfr_rr_count=%s qr=%s" % (
            len(parsed["answer"]) if parsed else "-", parsed["qr"] if parsed else "-"))
        obs["D9b"] = {"axfr_reply": bool(axfr_tcp),
                      "axfr_answer_count": len(parsed["answer"]) if parsed else None}
        case.check("D9-AUTH-ZONE", "axfr_allowed_with_auth_peer", True, bool(axfr_tcp))
        case.check("D9-AUTH-ZONE", "axfr_has_records", True,
                   bool(parsed) and len(parsed["answer"]) >= 1)
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D10 0x20
    case.begin("D10-0X20-ENCODING")
    seen = []

    def enc_handler(data, parsed, transport):
        seen.append(parsed["questions"][0]["name"] if parsed and parsed["questions"] else "")
        q = parsed["questions"][0]
        # 注意：192.0.2.0/24 在 dnsmasq 的 private_net() 名单里（rfc1035.c:422），
        # 用它做"公网"地址会被 rebind 保护一起拦掉。这里用真正的公网地址。
        return v6.dns_make_reply(parsed, [v6.a_rr(q["name"], "93.184.216.34", ttl=60)])

    up, up_port = start_upstream(handler=enc_handler)
    d = v6.start_dnsmasq(binp, """port=5363
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
do-0x20-encode
log-queries
log-facility=-
""" % up_port, adir, "d10", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5363)
        names_in = []
        for i in range(4):
            nm = "case%d.0x20.example" % i
            names_in.append(nm)
            c.q(nm, "A", qid=0x1000 + i, edns={}, timeout=2)
            time.sleep(0.15)
        v6.jline(D10="upstream_saw=%s" % seen)
        obs["D10"] = {"client_sent": names_in, "upstream_saw": seen,
                      "log": [l for l in d.log().splitlines() if "0x20" in l][:4]}
        # 上游必须收到大小写被改写的名字（至少一条不是全小写）
        case.check("D10-0X20-ENCODING", "upstream_saw_all_queries", 4, len(seen))
        case.check("D10-0X20-ENCODING", "some_upstream_name_has_uppercase", True,
                   any(any(ch.isupper() for ch in s) for s in seen))
        case.check("D10-0X20-ENCODING", "upstream_name_caseinsensitively_equal", True,
                   all(s.lower() in [n.lower() for n in names_in] for s in seen))
        # 每条上游名字的大小写模式不同（rand32 位图）
        case.check("D10-0X20-ENCODING", "case_patterns_not_all_identical", True,
                   len({s for s in seen}) > 1)
    finally:
        d.stop()
        up.stop()

    # 上游回不同大小写 → 丢弃 + 警告
    case.begin("D10b-0X20-MISMATCH")
    mismatch_up, mismatch_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5364
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
do-0x20-encode
log-queries
log-facility=-
""" % mismatch_port, adir, "d10b", wait_pattern=r"started, version")

    def mism(data, parsed, transport):
        q = parsed["questions"][0]
        # 强制回全小写（与随机位图不一致）
        return v6.dns_make_reply(parsed, [v6.a_rr(q["name"].lower(), "192.0.2.99", ttl=60)],
                                 qname_override=q["name"].lower())

    mismatch_up.handler = mism
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5364)
        r = c.q("mismatch.0x20.example", "A", qid=0x1101, edns={}, timeout=3)
        log = d.log()
        v6.jline(D10b="reply=%s addrs=%s warn=%s" % (
            r["rcode_name"] if r else "none", v6.answer_addrs(r) if r else None,
            "Case mismatch" in log))
        obs["D10b"] = {"reply_rcode": r["rcode_name"] if r else None,
                       "addrs": v6.answer_addrs(r) if r else None,
                       "case_mismatch_logged": "Case mismatch" in log,
                       "log": [l for l in log.splitlines() if "0x20" in l or "mismatch" in l][:4]}
        case.check("D10-0X20-ENCODING", "case_mismatch_logged", True, "Case mismatch" in log)
        case.check("D10-0X20-ENCODING", "mismatched_answer_not_accepted", True,
                   r is None or v6.answer_addrs(r) != ["192.0.2.99"])
    finally:
        d.stop()
        mismatch_up.stop()

    # ---------------------------------------------------------------- D11 EDNS 注入
    # --add-mac 的 MAC 只能来自 dnsmasq 自己维护的 ARP/ND 缓存（edns0.c add_mac →
    # arp.c find_mac）。loopback 上没有链路层地址，所以必须用 veth + 独立客户端 netns，
    # 并先让客户端 ping 一次服务端，ARP 表里才有条目（实测：不 ping 就没有 65001）。
    case.begin("D11-ADD-MAC")
    v6.up("lo")
    mac_cli = v6.Ns("dnscli")
    v6.veth_move("dm0", "dmc0", mac_cli)
    v6.up("dm0")
    v6.up("dmc0", ns=mac_cli)
    v6.up("lo", ns=mac_cli)
    v6.addr("10.60.0.1/24", "dm0")
    v6.addr("10.60.0.2/24", "dmc0", ns=mac_cli)
    time.sleep(0.3)
    mac_cli.run(["ping", "-c", "1", "-W", "2", "10.60.0.1"], check=False)
    time.sleep(0.3)
    client_mac = None
    for line in v6.run(["ip", "neigh", "show", "dev", "dm0"]).stdout.splitlines():
        if "lladdr" in line:
            client_mac = line.split("lladdr")[1].split()[0].replace(":", "")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5365
no-resolv
listen-address=10.60.0.1
bind-interfaces
server=127.0.0.1#%d
add-mac
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d11", wait_pattern=r"started, version")

    DNS_Q = r"""
import socket, struct, sys
def name(n):
    o = b""
    for l in n.split("."):
        o += bytes([len(l)]) + l.encode()
    return o + b"\0"
with_opt = len(sys.argv) < 6 or sys.argv[5] == "1"
q = struct.pack("!HHHHHH", int(sys.argv[3], 16) & 0xFFFF, 0x0100, 1, 0, 0,
                1 if with_opt else 0)
q += name(sys.argv[2]) + struct.pack("!HH", 1, 1)
if with_opt:
    q += b"\0" + struct.pack("!HHIH", 41, 1232, 0, 0)
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(3)
s.sendto(q, (sys.argv[1], int(sys.argv[4])))
d, _ = s.recvfrom(4096)
print(d.hex())
"""
    try:
        time.sleep(0.4)
        # 客户端**不带** OPT（第三参数 opt=0），检验 dnsmasq 加的伪头是否被剥掉
        res = mac_cli.run([sys.executable, "-c", DNS_Q, "10.60.0.1", "mac.example",
                           "1", "5365", "0"])
        raw_reply = bytes.fromhex(res.stdout.strip()) if res.stdout.strip() else None
        raw_up = up.raw_of() if up.queries else b""
        parsed_up = v6.parse_dns(raw_up) if raw_up else None
        mac_opt = None
        if parsed_up and parsed_up.get("opt"):
            rd = parsed_up["opt"]["rdata"]
            i = 0
            while i + 4 <= len(rd):
                code, ln = struct.unpack("!HH", rd[i:i + 4])
                if code == 65001:
                    mac_opt = rd[i + 4:i + 4 + ln].hex()
                i += 4 + ln
        client_sees_opt = bool(v6.parse_dns(raw_reply) and v6.parse_dns(raw_reply)["opt"]) \
            if raw_reply else False
        v6.jline(D11="client_mac=%s upstream_opt65001=%s client_reply_has_opt=%s" % (
            client_mac, mac_opt, client_sees_opt))
        obs["D11"] = {"client_mac": client_mac, "upstream_opt_65001": mac_opt,
                      "client_reply_has_opt": client_sees_opt}
        case.check("D11-ADD-MAC", "upstream_received_option_65001", True,
                   mac_opt is not None)
        case.check("D11-ADD-MAC", "injected_mac_equals_client_mac", client_mac, mac_opt)
        # 客户端本来没带 OPT，dnsmasq 加过伪头，回包时必须剥掉（RFC 6891 一致性）
        case.check("D11-ADD-MAC", "client_pseudoheader_stripped", False, client_sees_opt)
        n1 = len(up.queries)
        mac_cli.run([sys.executable, "-c", DNS_Q, "10.60.0.1", "mac.example", "2", "5365", "0"])
        n2 = len(up.queries)
        obs["D11"]["upstream_calls"] = [n1, n2]
        # FREC_NO_CACHE：注入查询不缓存 → 第二次仍上游
        case.check("D11-ADD-MAC", "injected_query_not_cached", 2, n2)
    finally:
        d.stop()
        up.stop()

    case.begin("D11b-ADD-SUBNET")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5366
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
add-subnet=24,64
cache-size=150
log-queries
log-facility=-
""" % up_port, adir, "d11b", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        c = v6.DnsClient(LISTEN, 5366)
        r = c.q("ecs.example", "A", qid=0x1301, edns={}, timeout=3)
        raw = up.raw_of() if up.queries else b""
        parsed_up = v6.parse_dns(raw) if raw else None
        ecs = parsed_up.get("ecs") if parsed_up else None
        v6.jline(D11b="upstream_ecs=%s" % ecs)
        obs["D11b"] = {"ecs_hex": ecs,
                       "opt": parsed_up["opt"] if parsed_up else None}
        case.check("D11b-ADD-SUBNET", "upstream_received_ecs_option8", True, ecs is not None)
        # ECS option：family(2) source-prefix(1) scope-prefix(1) addr...
        if ecs:
            hx = ecs.replace(" ", "")
            family = int(hx[0:4], 16)
            src_pref = int(hx[4:6], 16)
            scope = int(hx[6:8], 16)
            addr = hx[8:]
            case.check("D11b-ADD-SUBNET", "ecs_family_ipv4", 1, family)
            case.check("D11b-ADD-SUBNET", "ecs_source_prefix_24", 24, src_pref)
            case.check("D11b-ADD-SUBNET", "ecs_scope_prefix_zero", 0, scope)
            case.check("D11b-ADD-SUBNET", "ecs_address_prefix_127_0_0", "7f0000", addr)
        # 第二次仍会上游（注入查询不缓存）
        n1 = len(up.queries)
        c.q("ecs.example", "A", qid=0x1302, edns={}, timeout=3)
        case.check("D11b-ADD-SUBNET", "injected_query_not_cached", 2, len(up.queries))
    finally:
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D12 max-tcp-connections
    # 重要前提：harness 一律 `dnsmasq -d`（README §4.2，userns 内无法降权），而
    # -d 就是 OPT_DEBUG；OPT_DEBUG 下 TCP 连接**不 fork**，全部在主进程里串行处理
    # （dnsmasq.c:2115/2215 的 fork 分支被跳过）。因此 --max-tcp-connections 的
    # 满槽效果在本 harness 里观察不到 —— 能观察到的是更粗的一条：一次只服务一个
    # TCP 连接，后续连接在内核 backlog 里排队，前一个关闭后才按序被服务。
    case.begin("D12-MAX-TCP-CONNECTIONS")
    up, up_port = start_upstream()
    d = v6.start_dnsmasq(binp, """port=5367
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
max-tcp-connections=20
log-queries
log-facility=-
""" % up_port, adir, "d12", wait_pattern=r"started, version")
    held = []
    try:
        time.sleep(0.4)
        # conn A：查询后保持打开
        bodyA, sockA, errA = v6.tcp_query(
            LISTEN, 5367, v6.build_query("holdA.example", "A", qid=0x1401, edns={}),
            timeout=4, keep_open=True)
        # conn B：并发第二连接，A 未关时拿不到应答
        t0 = time.time()
        bodyB, sockB, errB = v6.tcp_query(
            LISTEN, 5367, v6.build_query("holdB.example", "A", qid=0x1402, edns={}),
            timeout=3, keep_open=True)
        waited = time.time() - t0
        v6.jline(D12="A_answered=%s B_answered_while_A_open=%s B_err=%s waited=%.1fs"
                 % (bodyA is not None, bodyB is not None, errB, waited))
        obs["D12"] = {"A_answered": bodyA is not None,
                      "B_answered_while_A_open": bodyB is not None,
                      "B_err": errB, "waited_s": round(waited, 2),
                      "mode": "dnsmasq -d (OPT_DEBUG): TCP 不 fork，串行"}
        case.check("D12-MAX-TCP-CONNECTIONS", "first_tcp_conn_answered", True,
                   bodyA is not None)
        case.check("D12-MAX-TCP-CONNECTIONS", "second_conn_not_served_concurrently", False,
                   bodyB is not None)
        # 关掉 A 之后，B 应被服务（证明是排队而非拒绝）
        if sockA:
            sockA.close()
        served_after = None
        if sockB:
            try:
                sockB.settimeout(6)
                hdr = v6.recv_exact(sockB, 2)
                if hdr:
                    ln = struct.unpack("!H", hdr)[0]
                    served_after = v6.recv_exact(sockB, ln)
            except (socket.timeout, OSError):
                served_after = None
        v6.jline(D12b="B_served_after_A_closed=%s" % (served_after is not None))
        obs["D12"]["B_served_after_A_closed"] = served_after is not None
        case.check("D12-MAX-TCP-CONNECTIONS", "queued_conn_served_after_close", True,
                   served_after is not None)
        # 串行化也可从日志顺序看出
        log = d.log()
        qorder = [l.split("query[")[1].split("]")[1].split(" from")[0]
                  for l in log.splitlines() if "query[A]" in l]
        obs["D12"]["query_order"] = qorder
        case.check("D12-MAX-TCP-CONNECTIONS", "log_shows_serialized_queries", True,
                   len(qorder) >= 2)
    finally:
        for _, sk, _ in held:
            try:
                sk.close()
            except Exception:
                pass
        d.stop()
        up.stop()

    # ---------------------------------------------------------------- D13 dns-forward-max
    # --dns-forward-max=1 + 上游不回包 → 第二个并发查询收到 REFUSED。
    # 恢复要靠 get_new_frec 回收超过 4*TIMEOUT（TIMEOUT=10 → 40 秒）的陈旧记录
    # （forward.c:3145 附近），所以"槽释放后立即恢复"不成立。
    case.begin("D13-DNS-FORWARD-MAX")
    hold = {"drop": True}
    up, up_port = start_upstream(handler=lambda data, parsed, transport:
                                 None if hold["drop"] else v6.default_upstream_handler(
                                     data, parsed, transport))
    d = v6.start_dnsmasq(binp, """port=5368
no-resolv
listen-address=127.0.0.1
bind-interfaces
server=127.0.0.1#%d
dns-forward-max=1
log-queries
log-facility=-
""" % up_port, adir, "d13", wait_pattern=r"started, version")
    try:
        time.sleep(0.4)
        s1 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s1.settimeout(4)
        s1.sendto(v6.build_query("hold.example", "A", qid=0x1501, edns={}), (LISTEN, 5368))
        time.sleep(0.6)
        c = v6.DnsClient(LISTEN, 5368)
        r2 = c.q("second.example", "A", qid=0x1502, edns={}, timeout=2)
        v6.jline(D13="second_rcode=%s" % (r2["rcode_name"] if r2 else "none"))
        obs["D13"] = {"second_rcode": r2["rcode_name"] if r2 else None,
                      "ede": r2["ede"] if r2 else None}
        case.check("D13-DNS-FORWARD-MAX", "table_full_returns_refused", "REFUSED",
                   r2["rcode_name"] if r2 else "none")
        # 放宽上游并关闭挂起的 socket：短时间内仍应 REFUSED（陈旧记录未到期）
        hold["drop"] = False
        s1.close()
        time.sleep(1.0)
        r3 = c.q("second.example", "A", qid=0x1503, edns={}, timeout=2)
        obs["D13"]["immediately_after"] = r3["rcode_name"] if r3 else None
        case.check("D13-DNS-FORWARD-MAX", "still_refused_before_stale_expiry", "REFUSED",
                   r3["rcode_name"] if r3 else "none")
        # 等超过 4*TIMEOUT(=40s) 后应恢复
        recovered = None
        for attempt in range(12):
            time.sleep(5)
            r = c.q("second.example", "A", qid=0x1510 + attempt, edns={}, timeout=3)
            recovered = r["rcode_name"] if r else "none"
            if recovered == "NOERROR":
                break
        v6.jline(D13b="recovered=%s after_wait=%ss" % (recovered, 5 * (attempt + 1)))
        obs["D13"]["recovered_after_s"] = 5 * (attempt + 1)
        obs["D13"]["recovered_rcode"] = recovered
        case.check("D13-DNS-FORWARD-MAX", "recovers_after_4x_timeout", "NOERROR",
                   recovered)
    finally:
        d.stop()
        up.stop()

    with open(os.path.join(adir, "obs.json"), "w") as f:
        json.dump(obs, f, indent=2, default=str)
    return case.result(adir)


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        v6.Ns.cleanup()
