#!/usr/bin/env python3
"""cases/v6-stateful.py — DHCPv6 有状态（IA_NA）报文级用例。

覆盖（任务 A）：
  A1  SOLICIT→ADVERTISE→REQUEST→REPLY，IA_NA 分配、T1/T2、preferred/valid
  A2  客户端请求更短寿命 → calculate_times 的钳制；preferred>valid 时被忽略
  A3  RENEW 续期（do_fuzz=1，T1/T2 带抖动）
  A4  REBIND 续期（无 server-id）
  A5  RELEASE 释放（含"无绑定"路径）
  A6  CONFIRM 在链路上/不在链路上
  A7  地址池耗尽（NoAddrsAvail）
  A8  --dhcp-duid 与默认 DUID 的重启持久性
  A9  address6_allocate 的确定性（同 client-id+IAID 重启后仍拿同一地址；改 IAID 改变地址）

用法：
  unshare -Urn --map-root-user python3 cases/v6-stateful.py [--bin PATH] [--repeat N]
  （脚本自身会自动 unshare，可直接 python3 cases/v6-stateful.py）

输出：CASE_BEGIN / OBS / CHECK / CASE_RESULT 行，一行一条，便于 grep。
产物：${V6_ARTIFACTS:-/tmp/dnsmasq-v6}-stateful/<ts>/{*.conf,*.log,*.leases,obs.json}

证据边界：合成 DHCPv6 报文，不模拟真实客户端固件与重传时序（README §0）。
"""

import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import importlib.util

_spec = importlib.util.spec_from_file_location(
    "v6lib", os.path.join(os.path.dirname(os.path.abspath(__file__)), "v6-lib.py"))
v6 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v6)

PREFIX = "2001:db8:1:"
RANGE = "2001:db8:1::100,2001:db8:1::1ff,64"
LEASE = 86400


def base_conf(workdir, leases, range_spec=RANGE, extra=""):
    return """port=0
interface=srv0
bind-dynamic
dhcp-leasefile=%s
dhcp-range=%s
log-dhcp
%s
""" % (leases, range_spec, extra)


def topo():
    v6.run(["ip", "link", "add", "srv0", "type", "veth", "peer", "name", "cli0"])
    v6.up("lo")
    v6.up("srv0")
    v6.up("cli0")
    v6.addr("2001:db8:1::1/64", "srv0")
    # 客户端必须有 link-local：组播发送的源地址与 ND 项都依赖它。
    v6.mac("cli0", "02:00:00:53:00:01")
    v6.addr("fe80::53:1/64", "cli0")


def main():
    v6.reexec_in_userns()
    args = sys.argv[1:]
    binp = v6.BIN_DEFAULT
    repeat = 1
    i = 0
    while i < len(args):
        if args[i] == "--bin":
            binp = args[i + 1]; i += 2
        elif args[i] == "--repeat":
            repeat = int(args[i + 1]); i += 2
        else:
            i += 1
    adir = v6.artifacts_dir("stateful")
    case = v6.Case("v6-stateful", binp)
    topo()
    duid = v6.duid_ll(bytes.fromhex("020000530001"))
    cli = v6.V6Client("cli0", duid)
    obs = {}

    def addr_of(rep):
        return rep["ia_addrs"][0]["addr"] if rep.get("ia_addrs") else None

    def run_srr(cid, xid_base=0x100000, conf=None, leases=None, iaid=1,
                request_pref=0, request_valid=0, wait=None):
        """SOLICIT→ADVERTISE→REQUEST→REPLY 一轮，返回 (adv, rep, daemon, path)。"""
        ld = os.path.join(adir, leases or (cid + ".leases"))
        d = v6.start_dnsmasq(binp, conf or base_conf(adir, ld), adir, cid,
                             wait_pattern=wait or r"sockets bound")
        try:
            xid = xid_base + 1
            pkt = cli.solicit(xid, iaid=iaid, extra=[(8, b"\x00\x00")])
            raw, _ = cli.exchange(pkt, lambda p: p[0] == 2 and p[1:4] == pkt[1:4], timeout=6)
            adv = v6.summarize_reply(raw) if raw else None
            rep = None
            if adv and adv.get("server_id"):
                xid2 = xid_base + 2
                a = addr_of(adv)
                pkt2 = cli.request(xid2, adv["server_id"], iaid, a,
                                   request_pref, request_valid)
                raw2, _ = cli.exchange(pkt2, lambda p: p[0] == 7 and p[1:4] == pkt2[1:4],
                                       timeout=6)
                rep = v6.summarize_reply(raw2) if raw2 else None
            return adv, rep, d, ld
        except Exception:
            d.stop()
            raise

    # ---------------------------------------------------------------- A1
    case.begin("A1-SOLICIT-ADVERTISE-REQUEST-REPLY")
    adv, rep, d, ld = run_srr("a1")
    d.stop()
    if adv and rep:
        a = addr_of(adv)
        ia = rep["ia_na"]
        ia_addr = rep["ia_addrs"][0]
        v6.jline(A1="adv_type=%s rep_type=%s addr=%s t1=%d t2=%d pl=%d vl=%d"
                 % (adv["type_name"], rep["type_name"], ia_addr["addr"],
                    ia["t1"], ia["t2"], ia_addr["preferred"], ia_addr["valid"]))
        obs["A1"] = {"adv": adv["type_name"], "rep": rep["type_name"],
                     "addr": ia_addr["addr"], "t1": ia["t1"], "t2": ia["t2"],
                     "preferred": ia_addr["preferred"], "valid": ia_addr["valid"],
                     "server_duid": adv["server_id"].hex()} if adv["server_id"] else {}
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "adv_msg_type", "ADVERTISE",
                   adv["type_name"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "rep_msg_type", "REPLY",
                   rep["type_name"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "addr_same_in_adv_rep", a,
                   ia_addr["addr"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "addr_in_range",
                   True, int(ia_addr["addr"].rsplit("::", 1)[-1], 16) >= 0x100)
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "valid_equals_lease", LEASE,
                   ia_addr["valid"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "preferred_equals_lease", LEASE,
                   ia_addr["preferred"])
        # calculate_times[rfc3315.c:1828] + end_ia 无抖动：T1=min/2，T2=min*7/8
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "t1_is_half_valid", LEASE // 2,
                   ia["t1"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "t2_is_7_8_valid",
                   (LEASE // 8) * 7, ia["t2"])
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "server_id_is_duid_llt_prefix",
                   "0001", adv["server_id"][:2].hex())
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "client_id_echoed", duid.hex(),
                   rep["client_id"].hex() if rep.get("client_id") else "")
        lease = v6.parse_leases6(ld)
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "lease_persisted", 1,
                   len(lease["leases"]))
        obs["A1_lease_file"] = lease
    else:
        case.check("A1-SOLICIT-ADVERTISE-REQUEST-REPLY", "reply_present", True, False)

    # ---------------------------------------------------------------- A2
    # calculate_times：客户端请求更短的 preferred/valid 被采纳；preferred>valid 被忽略。
    for cid, pref, val, tag in (("a2a", 1000, 2000, "short"), ("a2b", 5000, 1000, "pref_gt_valid")):
        case.begin("A2-calculate_times-" + tag)
        adv, rep, d, ld = run_srr(cid, request_pref=pref, request_valid=val)
        d.stop()
        if rep and rep["ia_addrs"]:
            ia = rep["ia_na"]; iaa = rep["ia_addrs"][0]
            v6.jline(A2=tag, pref_req=pref, val_req=val,
                     preferred=iaa["preferred"], valid=iaa["valid"],
                     t1=ia["t1"], t2=ia["t2"])
            obs["A2-" + tag] = {"preferred": iaa["preferred"], "valid": iaa["valid"],
                                "t1": ia["t1"], "t2": ia["t2"]}
            if tag == "short":
                case.check("A2-calculate_times-short", "preferred_capped", 1000, iaa["preferred"])
                case.check("A2-calculate_times-short", "valid_capped", 2000, iaa["valid"])
                case.check("A2-calculate_times-short", "t1_half_of_min", 500, ia["t1"])
                case.check("A2-calculate_times-short", "t2_7_8_of_min", 875, ia["t2"])
            else:
                case.check("A2-calculate_times-pref_gt_valid", "preferred_ignored", LEASE,
                           iaa["preferred"])
                case.check("A2-calculate_times-pref_gt_valid", "valid_ignored", LEASE,
                           iaa["valid"])
        else:
            case.check("A2-" + tag, "reply_present", True, False)

    # ---------------------------------------------------------------- A3/A4 RELEASE 需要连续会话
    case.begin("A3-A4-RENEW-REBIND")
    ld = os.path.join(adir, "a34.leases")
    d = v6.start_dnsmasq(binp, base_conf(adir, ld), adir, "a34",
                         wait_pattern=r"sockets bound")
    try:
        pkt = cli.solicit(0x300001, iaid=1)
        raw, _ = cli.exchange(pkt, lambda p: p[0] == 2, timeout=6)
        adv = v6.summarize_reply(raw)
        a = addr_of(adv)
        pkt2 = cli.request(0x300002, adv["server_id"], 1, a)
        raw2, _ = cli.exchange(pkt2, lambda p: p[0] == 7, timeout=6)
        rep = v6.summarize_reply(raw2)
        v6.jline(A3_got=a, valid=rep["ia_addrs"][0]["valid"])
        # RENEW：带 server-id，do_fuzz=1 → T1/T2 比 1/2、7/8 略小
        pkt3 = cli.renew(0x300003, adv["server_id"], 1, a)
        raw3, _ = cli.exchange(pkt3, lambda p: p[0] == 7, timeout=6)
        ren = v6.summarize_reply(raw3) if raw3 else None
        if ren and ren["ia_addrs"]:
            t1, t2 = ren["ia_na"]["t1"], ren["ia_na"]["t2"]
            v6.jline(A3_renew="addr=%s t1=%d t2=%d valid=%d"
                     % (ren["ia_addrs"][0]["addr"], t1, t2, ren["ia_addrs"][0]["valid"]))
            obs["A3"] = {"addr": ren["ia_addrs"][0]["addr"], "t1": t1, "t2": t2}
            case.check("A3-A4-RENEW-REBIND", "renew_type", "REPLY", ren["type_name"])
            case.check("A3-A4-RENEW-REBIND", "renew_same_addr", a, ren["ia_addrs"][0]["addr"])
            case.check("A3-A4-RENEW-REBIND", "renew_t1_le_half", True, t1 <= LEASE // 2)
            case.check("A3-A4-RENEW-REBIND", "renew_t2_le_7_8", True, t2 <= (LEASE // 8) * 7)
            case.check("A3-A4-RENEW-REBIND", "renew_t1_positive", True, t1 > 0)
        else:
            case.check("A3-A4-RENEW-REBIND", "renew_reply", True, False)
        # REBIND：无 server-id
        pkt4 = cli.rebind(0x300004, 1, a)
        raw4, _ = cli.exchange(pkt4, lambda p: p[0] == 7, timeout=6)
        reb = v6.summarize_reply(raw4) if raw4 else None
        if reb and reb["ia_addrs"]:
            v6.jline(A4_rebind="addr=%s t1=%d t2=%d"
                     % (reb["ia_addrs"][0]["addr"], reb["ia_na"]["t1"], reb["ia_na"]["t2"]))
            obs["A4"] = {"addr": reb["ia_addrs"][0]["addr"], "t1": reb["ia_na"]["t1"]}
            case.check("A3-A4-RENEW-REBIND", "rebind_type", "REPLY", reb["type_name"])
            case.check("A3-A4-RENEW-REBIND", "rebind_same_addr", a, reb["ia_addrs"][0]["addr"])
        else:
            case.check("A3-A4-RENEW-REBIND", "rebind_reply", True, False)

        # ------------------------------------------------------------ A5 RELEASE
        case.begin("A5-RELEASE")
        before = len(v6.parse_leases6(ld)["leases"])
        pkt5 = cli.release(0x300005, adv["server_id"], 1, a)
        raw5, _ = cli.exchange(pkt5, lambda p: p[0] == 7, timeout=6)
        rel = v6.summarize_reply(raw5) if raw5 else None
        st = rel.get("top_status") if rel else None
        v6.jline(A5_release="type=%s status=%s" % (rel["type_name"] if rel else "-",
                                                   st[1] if st else "-"))
        time.sleep(0.6)
        after = v6.parse_leases6(ld)["leases"]
        obs["A5"] = {"status": st, "leases_before": before, "leases_after": len(after)}
        case.check("A5-RELEASE", "reply_type", "REPLY", rel["type_name"] if rel else "-")
        case.check("A5-RELEASE", "status_success", "release received",
                   st[1] if st else "-")
        case.check("A5-RELEASE", "lease_removed", 0, len(after))

        # 再 RELEASE 一次：无绑定，IA 内 NoBinding
        pkt6 = cli.release(0x300006, adv["server_id"], 1, a)
        raw6, _ = cli.exchange(pkt6, lambda p: p[0] == 7, timeout=6)
        rel2 = v6.summarize_reply(raw6) if raw6 else None
        iast = rel2.get("ia_status") if rel2 else None
        v6.jline(A5_release_again="ia_status=%s" % (iast[1] if iast else "-"))
        case.check("A5-RELEASE", "second_release_no_binding", "no binding found",
                   iast[1] if iast else "-")
        case.check("A5-RELEASE", "second_release_code", 3,
                   iast[0] if iast else -1)

        # ------------------------------------------------------------ A6 CONFIRM
        case.begin("A6-CONFIRM")
        pkt7 = cli.confirm(0x300007, 1, [a])
        raw7, _ = cli.exchange(pkt7, lambda p: p[0] == 7, timeout=6)
        cf = v6.summarize_reply(raw7) if raw7 else None
        st7 = cf.get("top_status") if cf else None
        # 不在链路上的地址
        pkt8 = cli.confirm(0x300008, 1, ["2001:db8:dead::5"])
        raw8, _ = cli.exchange(pkt8, lambda p: p[0] == 7, timeout=6)
        cf2 = v6.summarize_reply(raw8) if raw8 else None
        st8 = cf2.get("top_status") if cf2 else None
        v6.jline(A6_confirm="onlink=%s offlink=%s"
                 % (st7[1] if st7 else "-", st8[1] if st8 else "-"))
        obs["A6"] = {"onlink": st7, "offlink": st8}
        case.check("A6-CONFIRM", "onlink_success_text", "all addresses still on link",
                   st7[1] if st7 else "-")
        case.check("A6-CONFIRM", "onlink_code_zero", 0, st7[0] if st7 else -1)
        case.check("A6-CONFIRM", "offlink_code", 4, st8[0] if st8 else -1)
        case.check("A6-CONFIRM", "offlink_text", "confirm failed", st8[1] if st8 else "-")
        case.check("A6-CONFIRM", "confirm_has_no_ia", False,
                   bool(cf and cf.get("ia_na")) if cf else "no-reply")
    finally:
        d.stop()

    # ---------------------------------------------------------------- A10 DECLINE
    # DECLINE 让 dnsmasq 不再把该地址分配给该客户端（addr_epoch++，dhcp6.c:1237 附近），
    # 并 prune 已有租约；全局仍回 Success（rfc3315.c:1275）。
    case.begin("A10-DECLINE")
    ld = os.path.join(adir, "a10.leases")
    d = v6.start_dnsmasq(binp, base_conf(adir, ld), adir, "a10",
                         wait_pattern=r"sockets bound")
    try:
        pkt = cli.solicit(0xa00001, iaid=1)
        raw, _ = cli.exchange(pkt, lambda p: p[0] == 2 and p[1:4] == pkt[1:4], timeout=6)
        adv = v6.summarize_reply(raw) if raw else None
        a = addr_of(adv) if adv else None
        if a:
            pkt2 = cli.request(0xa00002, adv["server_id"], 1, a)
            cli.exchange(pkt2, lambda p: p[0] == 7, timeout=6)
        time.sleep(0.3)
        before = [x["addr"] for x in v6.parse_leases6(ld)["leases"]]
        pkt3 = cli.decline(0xa00003, adv["server_id"], 1, a)
        raw3, _ = cli.exchange(pkt3, lambda p: p[0] == 7, timeout=6)
        dec = v6.summarize_reply(raw3) if raw3 else None
        st = dec.get("top_status") if dec else None
        time.sleep(0.6)
        after = [x["addr"] for x in v6.parse_leases6(ld)["leases"]]
        # DECLINE 后再 SOLICIT：不应再拿到同一地址
        pkt4 = cli.solicit(0xa00004, iaid=1)
        raw4, _ = cli.exchange(pkt4, lambda p: p[0] == 2, timeout=6)
        r4 = v6.summarize_reply(raw4) if raw4 else None
        a4 = addr_of(r4) if r4 else None
        v6.jline(A10="declined=%s leases_before=%s leases_after=%s next_offer=%s top_status=%s"
                 % (a, before, after, a4, st[1] if st else "-"))
        obs["A10"] = {"declined": a, "leases_before": before, "leases_after": after,
                      "next_offer": a4, "top_status": st}
        case.check("A10-DECLINE", "reply_type", "REPLY", dec["type_name"] if dec else "-")
        case.check("A10-DECLINE", "global_status_success", "success",
                   st[1] if st else "-")
        case.check("A10-DECLINE", "lease_pruned", 0, len(after))
        case.check("A10-DECLINE", "next_offer_is_different_addr", True,
                   a4 is not None and a4 != a)
    finally:
        d.stop()

    # ---------------------------------------------------------------- A7 耗尽
    case.begin("A7-POOL-EXHAUSTED")
    ld = os.path.join(adir, "a7.leases")
    conf = base_conf(adir, ld, range_spec="2001:db8:1::100,2001:db8:1::100,64")
    d = v6.start_dnsmasq(binp, conf, adir, "a7", wait_pattern=r"sockets bound")
    try:
        duid1 = v6.duid_ll(bytes.fromhex("020000530011"))
        c = v6.V6Client("cli0", duid1)
        pkt = c.solicit(0x700001, iaid=1)
        raw, _ = c.exchange(pkt, lambda p: p[0] == 2 and p[1:4] == pkt[1:4], timeout=6)
        r1 = v6.summarize_reply(raw) if raw else None
        a1 = r1["ia_addrs"][0]["addr"] if r1 and r1.get("ia_addrs") else None
        # 必须真的提交租约（REQUEST→REPLY），否则下一个 SOLICIT 仍能拿到同一地址
        if a1:
            pkt2 = c.request(0x700002, r1["server_id"], 1, a1)
            c.exchange(pkt2, lambda p: p[0] == 7, timeout=6)
        time.sleep(0.3)
        c.close()
        c2 = v6.V6Client("cli0", v6.duid_ll(bytes.fromhex("020000530012")))
        pkt3 = c2.solicit(0x700003, iaid=1)
        raw3, _ = c2.exchange(pkt3, lambda p: p[0] in (1, 2), timeout=6)
        r2 = v6.summarize_reply(raw3) if raw3 else None
        c2.close()
        s2 = (r2.get("ia_status") or r2.get("top_status")) if r2 else None
        v6.jline(A7_pool_size=1, first=a1 or "-",
                 second_type=(r2["type_name"] if r2 else "-"),
                 second_ia_addrs=(len(r2.get("ia_addrs") or []) if r2 else -1),
                 second_status=(s2[1] if s2 else "-"),
                 second_code=(s2[0] if s2 else -1))
        obs["A7"] = {"first": a1, "second_type": r2["type_name"] if r2 else None,
                     "second_status": s2,
                     "second_addrs": (r2.get("ia_addrs") or []) if r2 else None}
        case.check("A7-POOL-EXHAUSTED", "first_client_gets_addr", True, bool(a1))
        case.check("A7-POOL-EXHAUSTED", "second_client_no_addr", 0,
                   len(r2.get("ia_addrs") or []) if r2 else -1)
        case.check("A7-POOL-EXHAUSTED", "second_ia_status_code", 2,
                   r2["ia_status"][0] if r2 and r2.get("ia_status") else -1)
        case.check("A7-POOL-EXHAUSTED", "second_ia_status_text", "address unavailable",
                   r2["ia_status"][1] if r2 and r2.get("ia_status") else "-")
        case.check("A7-POOL-EXHAUSTED", "second_top_status_code", 2,
                   r2["top_status"][0] if r2 and r2.get("top_status") else -1)
        case.check("A7-POOL-EXHAUSTED", "second_top_status_text", "no addresses available",
                   r2["top_status"][1] if r2 and r2.get("top_status") else "-")
        case.check("A7-POOL-EXHAUSTED", "reply_still_addressed_to_client", True,
                   bool(r2 and r2.get("client_id") == v6.duid_ll(
                       bytes.fromhex("020000530012"))))
    finally:
        d.stop()

    # ---------------------------------------------------------------- A8 DUID
    # 变体：默认 DUID（DUID-LLT，时间字段参与）vs --dhcp-duid（DUID-EN）；
    # 关键变量是租约文件里是否已有 `duid` 行（lease.c:48 启动时读回并覆盖配置）。
    case.begin("A8-DUID-PERSISTENCE")

    def duid_after_start(leases_path, extra=(), tag="a8", commit=False):
        d = v6.start_dnsmasq(binp, base_conf(adir, leases_path), adir, tag,
                             extra=list(extra), wait_pattern=r"sockets bound")
        try:
            pkt = cli.solicit(0x800000, iaid=1, want_addr=commit)
            raw, _ = cli.exchange(pkt, lambda p: p[0] == 2, timeout=6)
            r = v6.summarize_reply(raw) if raw else None
            if commit and r and r.get("ia_addrs"):
                p = cli.request(0x800001, r["server_id"], 1, r["ia_addrs"][0]["addr"])
                cli.exchange(p, lambda p2: p2[0] == 7, timeout=6)
            time.sleep(0.4)
            return (r["server_id"].hex() if r and r.get("server_id") else "-"), d
        finally:
            d.stop()

    seen = {}
    # A8a: 默认 DUID，租约文件持久且首轮已提交租约 → 重启后应不变
    ld = os.path.join(adir, "a8a.leases")
    seq_a = []
    for i in range(2):
        v, _ = duid_after_start(ld, tag="a8a-%d" % i, commit=True)
        seq_a.append(v)
    seen["default_with_leasefile"] = seq_a

    # A8b: 默认 DUID，每次全新租约文件 → DUID-LLT 的时间字段每次不同
    seq_b = []
    for i in range(2):
        path = os.path.join(adir, "a8b-%d.leases" % i)
        if os.path.exists(path):
            os.unlink(path)
        if i:
            # DUID-LLT 的时间字段精度是秒：两次启动落在同一秒会得到同一 DUID，
            # 所以必须间隔 >1s 才能观察到"无持久租约文件时 DUID 会变"。
            time.sleep(1.6)
        v, _ = duid_after_start(path, tag="a8b-%d" % i, commit=True)
        seq_b.append(v)
    seen["default_fresh_leasefile"] = seq_b

    # A8c: --dhcp-duid，但租约文件里已有默认 DUID → 配置被忽略
    ld_c = os.path.join(adir, "a8c.leases")
    v, _ = duid_after_start(ld_c, tag="a8c-seed", commit=True)
    explicit = ["--dhcp-duid=1234,00:11:22:33:44:55:66:77"]
    v_c, _ = duid_after_start(ld_c, extra=explicit, tag="a8c-ignored")
    seen["explicit_with_existing_duid"] = [v, v_c]

    # A8d: --dhcp-duid + 全新租约文件 → DUID-EN
    ld_d = os.path.join(adir, "a8d.leases")
    if os.path.exists(ld_d):
        os.unlink(ld_d)
    v_d, _ = duid_after_start(ld_d, extra=explicit, tag="a8d")
    v_d2, _ = duid_after_start(ld_d, extra=explicit, tag="a8d-restart")
    seen["explicit_fresh"] = [v_d, v_d2]

    v6.jline(A8_default_with_leasefile=",".join(seen["default_with_leasefile"]),
             A8_default_fresh_leasefile=",".join(seen["default_fresh_leasefile"]),
             A8_explicit_with_existing_duid=",".join(seen["explicit_with_existing_duid"]),
             A8_explicit_fresh=",".join(seen["explicit_fresh"]))
    obs["A8"] = seen
    case.check("A8-DUID-PERSISTENCE", "default_duid_stable_with_persistent_leasefile", True,
               len(set(seen["default_with_leasefile"])) == 1
               and seen["default_with_leasefile"][0] != "-")
    case.check("A8-DUID-PERSISTENCE", "default_duid_type_llt", "0001",
               seen["default_with_leasefile"][0][:4])
    case.check("A8-DUID-PERSISTENCE", "default_duid_changes_without_leasefile", True,
               seen["default_fresh_leasefile"][0] != seen["default_fresh_leasefile"][1])
    case.check("A8-DUID-PERSISTENCE", "default_duid_llt_time_field_differs", True,
               seen["default_fresh_leasefile"][0][8:16]
               != seen["default_fresh_leasefile"][1][8:16])
    case.check("A8-DUID-PERSISTENCE", "default_duid_llt_mac_is_first_iface_mac",
               "020000530001", seen["default_fresh_leasefile"][0][16:])
    case.check("A8-DUID-PERSISTENCE", "dhcp_duid_ignored_when_leasefile_has_duid", True,
               seen["explicit_with_existing_duid"][0] == seen["explicit_with_existing_duid"][1])
    case.check("A8-DUID-PERSISTENCE", "dhcp_duid_honoured_on_fresh_leasefile", "0002000004d2",
               seen["explicit_fresh"][0][:12])
    case.check("A8-DUID-PERSISTENCE", "dhcp_duid_body_verbatim", "0011223344556677",
               seen["explicit_fresh"][0][12:])
    case.check("A8-DUID-PERSISTENCE", "dhcp_duid_survives_restart_via_leasefile", True,
               seen["explicit_fresh"][0] == seen["explicit_fresh"][1])

    # ---------------------------------------------------------------- A9 确定性
    # address6_allocate[dhcp6.c:492] 用 SDBM 哈希 (iaid, client-id) 取 offset，
    # 所以同一 (clid, iaid) 在**全新租约文件**下仍应得到同一地址；改 IAID 应改地址。
    case.begin("A9-ADDRESS6-ALLOCATE-DETERMINISM")

    def fresh_alloc(path, iaid, xid):
        if os.path.exists(path):
            os.unlink(path)
        d = v6.start_dnsmasq(binp, base_conf(adir, path), adir,
                             "a9-%d-%d" % (iaid, xid), wait_pattern=r"sockets bound")
        try:
            pkt = cli.solicit(xid, iaid=iaid)
            raw, _ = cli.exchange(pkt, lambda p: p[0] == 2 and p[1:4] == pkt[1:4], timeout=6)
            r = v6.summarize_reply(raw) if raw else None
            return addr_of(r) if r else None
        finally:
            d.stop()

    got7 = [fresh_alloc(os.path.join(adir, "a9-i7-%d.leases" % i), 7, 0x900000 + i)
            for i in range(2)]
    got9 = fresh_alloc(os.path.join(adir, "a9-i9.leases"), 9, 0x900010)
    v6.jline(A9_addr_iaid7=got7, A9_addr_iaid9=got9)
    obs["A9"] = {"iaid7": got7, "iaid9": got9}
    case.check("A9-ADDRESS6-ALLOCATE-DETERMINISM", "same_iaid_same_addr_across_restart",
               True, got7[0] is not None and got7[0] == got7[1])
    case.check("A9-ADDRESS6-ALLOCATE-DETERMINISM", "different_iaid_differs", True,
               got9 is not None and got9 != got7[0])
    # 对照：地址确实落在池内
    case.check("A9-ADDRESS6-ALLOCATE-DETERMINISM", "addr_within_pool", True,
               all(a is not None and 0x100 <= int(a.split("::")[-1], 16) <= 0x1ff
                   for a in (got7[0], got9)))

    with open(os.path.join(adir, "obs.json"), "w") as f:
        json.dump(obs, f, indent=2, default=str)
    cli.close()
    return case.result(adir)


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        v6.Ns.cleanup()
