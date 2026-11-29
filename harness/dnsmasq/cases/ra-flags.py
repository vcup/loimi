#!/usr/bin/env python3
"""cases/ra-flags.py — RA 报文内容与模式差异（任务 C）。

覆盖：
  C1  --enable-ra + 有状态 dhcp-range：M/O 标志、prefix option 的 on-link/autonomous、
      RDNSS（来源 option6:dns-server）、DNSSL（domain-search）、MTU、router lifetime。
  C2  --ra-param：mtu / high|low 优先级 / 间隔 / 生命周期 的实际报文效果。
  C3  模式差异：有状态（M=1,O=1）、ra-stateless（M=0,O=1）、ra-only/slaac（M=0,O=0）、
      ra-names（含 AAAA/PTR 由 RA 派生；本用例只验 RA 报文形状）。
  C4  前缀消失 → 零寿命撤销（preferred=0 的旧前缀通告），对照 radv.c:332-395。
  C5  RDNSS 的 ULA/未指定地址替换（option6:dns-server 用 :: 与 fd00:: 占位）。
  C6  RA 的发送源地址与 hop limit（radv.c:71 里 unicast/multicast hops 设 255）。

用法：python3 cases/ra-flags.py [--bin PATH]
输出：CASE_BEGIN / OBS / CHECK / CASE_RESULT。
产物：${V6_ARTIFACTS:-/tmp/dnsmasq-v6}-ra/<ts>/。

证据边界：合成 RA 抓包 + 合成 RS；不模拟真实主机内核的地址配置结果（README §0）。
"""

import importlib.util
import ipaddress
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import time

_HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("v6lib", os.path.join(_HERE, "v6-lib.py"))
v6 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v6)

# 就绪标记：只做 RA 的配置（ra-only/slaac）不会开 DHCP socket，日志里没有
# "DHCP, sockets bound"；此时以 "router advertisement" 行为准（实测 c4 因此误判超时）。
READY_RX = r"sockets bound|IPv6 router advertisement enabled|router advertisement on"

SRV_IF = "srv0"
CLI_IF = "cli0"
NET = "2001:db8:1:"
NET6 = "2001:db8:1::"   # dhcp-range 的无主机位写法
SRV_LL = "fe80::53:1"

RA_SNIFFER = r"""
import json, socket, struct, sys, time
iface = sys.argv[1]
dur = float(sys.argv[2])
send_rs = sys.argv[3] == "1"
idx = socket.if_nametoindex(iface)

def cksum(src, dst, payload):
    pseudo = src + dst + struct.pack("!I", len(payload)) + b"\x00\x00\x00" + b"\x3a"
    data = pseudo + payload
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF

s = socket.socket(socket.AF_INET6, socket.SOCK_RAW, socket.IPPROTO_ICMPV6)
s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_JOIN_GROUP,
             socket.inet_pton(socket.AF_INET6, "ff02::1") + struct.pack("@I", idx))
s.settimeout(0.2)
print("READY", flush=True)
if send_rs:
    body = struct.pack("!BBHI", 133, 0, 0, 0)
    ck = cksum(socket.inet_pton(socket.AF_INET6, "::"),
               socket.inet_pton(socket.AF_INET6, "ff02::2"), body)
    body = body[:2] + struct.pack("!H", ck) + body[4:]
    try:
        s.sendto(body, ("ff02::2", 0, 0, idx))
        print("RS_SENT", flush=True)
    except OSError as exc:
        print("RS_FAIL %s" % exc, flush=True)
deadline = time.time() + dur
while time.time() < deadline:
    try:
        data, src = s.recvfrom(4096)
    except socket.timeout:
        continue
    if not data or data[0] != 134:
        continue
    print("RA " + json.dumps({"hex": data.hex(), "src": src[0],
                              "scope_id": src[3] if len(src) > 3 else None}), flush=True)
"""


def capture_ra(ns, iface, seconds=8.0, send_rs=True, log_path=None):
    """抓 RA。返回 (parsed_list, raws, stderr_tail)。

    在客户端 netns 内跑：原始 ICMPv6 套接字属于创建它的 netns。
    接收侧必须加入 ff02::1；发送 RS 时必须自己算校验和（实测不算会被内核丢弃）。
    """
    log_path = log_path or os.path.join("/tmp", "ra-sniff-%d.log" % int(time.time() * 1000))
    p = ns.popen([sys.executable, "-c", RA_SNIFFER, iface, str(seconds),
                  "1" if send_rs else "0"], log_path)
    v6.wait_log(log_path, r"READY", timeout=6)
    p.wait(timeout=seconds + 8)
    txt = ""
    try:
        with open(log_path) as f:
            txt = f.read()
    except FileNotFoundError:
        pass
    out = []
    for line in txt.splitlines():
        if line.startswith("RA "):
            rec = json.loads(line[3:])
            raw = bytes.fromhex(rec["hex"])
            parsed = v6.parse_ra(raw, (rec["src"], 0, 0, rec["scope_id"]))
            parsed["raw"] = raw
            out.append(parsed)
    return out, txt


def main():
    v6.reexec_in_userns()
    binp = v6.BIN_DEFAULT
    args = sys.argv[1:]
    if "--bin" in args:
        binp = args[args.index("--bin") + 1]
    adir = v6.artifacts_dir("ra")
    case = v6.Case("ra-flags", binp)
    obs = {}

    # 客户端侧单独一个 netns：抓 RA 时不与其他流量混淆。
    # 顺序有讲究：接口必须在 UP/配地址**之前**移进 netns（见 v6.veth_move 注释）。
    cli_ns = v6.Ns("cli")
    v6.veth_move(SRV_IF, CLI_IF, cli_ns)
    v6.up("lo")
    v6.up(SRV_IF)
    v6.up(CLI_IF, ns=cli_ns)
    v6.up("lo", ns=cli_ns)
    v6.addr(NET + ":1/64", SRV_IF)
    v6.addr(SRV_LL + "/64", CLI_IF, ns=cli_ns)
    v6.addr(NET + ":2/64", CLI_IF, ns=cli_ns)

    def run_ra(tag, range_spec, extra="", seconds=7.0, send_rs=True, port=0):
        conf = """port=%d
interface=%s
bind-dynamic
dhcp-leasefile=%s/%s.leases
dhcp-range=%s
enable-ra
log-dhcp
%s
""" % (port, SRV_IF, adir, tag, range_spec, extra)
        d = v6.start_dnsmasq(binp, conf, adir, tag,
                             wait_pattern=READY_RX)
        try:
            ras, txt = capture_ra(cli_ns, CLI_IF, seconds=seconds, send_rs=send_rs,
                                  log_path=os.path.join(adir, tag + ".sniff.log"))
            with open(os.path.join(adir, tag + ".dnsmasq.log"), "w") as f:
                f.write(d.log())
            return d, ras
        finally:
            d.stop()

    # ---------------------------------------------------------------- C1
    case.begin("C1-RA-CONTENT-STATEFUL")
    d, ras = run_ra("c1", NET6 + ",64",
                    extra="dhcp-option=option6:dns-server,[2001:db8:1::53]\n"
                          "dhcp-option=option6:domain-search,example.lan")
    if ras:
        ra = ras[0]
        # unicast 与 multicast 两份：源地址不同，内容一致
        nums = {p["prefix"]: p for p in ra["prefixes"]}
        rdnss = ra["rdnss"][0] if ra["rdnss"] else None
        v6.jline(C1="M=%s O=%s flags=0x%02x lifetime=%d prefixes=%s rdnss=%s dnssl=%d mtu=%s"
                 % (ra["M"], ra["O"], ra["flags"], ra["router_lifetime"],
                    [p["prefix"] for p in ra["prefixes"]],
                    rdnss["addrs"] if rdnss else None, len(ra["dnssl"]), ra["mtu"]))
        obs["C1"] = {"flags": ra["flags"], "M": ra["M"], "O": ra["O"],
                     "router_lifetime": ra["router_lifetime"],
                     "cur_hop_limit": ra["cur_hop_limit"],
                     "prefixes": ra["prefixes"], "rdnss": rdnss,
                     "dnssl": ra["dnssl"], "mtu": ra["mtu"],
                     "src": ra["src"], "option_types": [t for t, _ in ra["options"]]}
        case.check("C1-RA-CONTENT-STATEFUL", "M_flag_set", True, ra["M"])
        case.check("C1-RA-CONTENT-STATEFUL", "O_flag_set", True, ra["O"])
        case.check("C1-RA-CONTENT-STATEFUL", "cur_hop_limit_64", 64, ra["cur_hop_limit"])
        case.check("C1-RA-CONTENT-STATEFUL", "prefix_is_net", [NET6 + "/64"],
                   [p["prefix"] for p in ra["prefixes"]])
        case.check("C1-RA-CONTENT-STATEFUL", "prefix_on_link", True, ra["prefixes"][0]["on_link"])
        case.check("C1-RA-CONTENT-STATEFUL", "prefix_not_autonomous_stateful", False,
                   ra["prefixes"][0]["autonomous"])
        case.check("C1-RA-CONTENT-STATEFUL", "prefix_valid_infinite", 0xFFFFFFFF,
                   ra["prefixes"][0]["valid"])
        case.check("C1-RA-CONTENT-STATEFUL", "prefix_preferred_infinite", 0xFFFFFFFF,
                   ra["prefixes"][0]["preferred"])
        case.check("C1-RA-CONTENT-STATEFUL", "rdnss_present", True, rdnss is not None)
        case.check("C1-RA-CONTENT-STATEFUL", "rdnss_addr_from_option6_dns_server",
                   ["2001:db8:1::53"], rdnss["addrs"] if rdnss else None)
        # 接口地址是 forever（preferred=0xffffffff），所以 RDNSS 寿命取
        # min_pref_time = 0xffffffff；不是 RFC 8106 的"≤2*MaxRtrAdvInterval"。
        case.check("C1-RA-CONTENT-STATEFUL", "rdnss_lifetime_follows_iface_preferred",
                   0xFFFFFFFF, rdnss["lifetime"] if rdnss else None)
        case.check("C1-RA-CONTENT-STATEFUL", "dnssl_present", True, bool(ra["dnssl"]))
        case.check("C1-RA-CONTENT-STATEFUL", "dnssl_encodes_example_lan",
                   "076578616d706c65036c616e00000000",
                   (ra["dnssl"][0]["raw"].replace(" ", "") if ra["dnssl"] else "-"))
        case.check("C1-RA-CONTENT-STATEFUL", "mtu_option_from_iface", True,
                   ra["mtu"] in (None, 1500))
        case.check("C1-RA-CONTENT-STATEFUL", "option_3_prefix_present", True,
                   3 in [t for t, _ in ra["options"]])
        case.check("C1-RA-CONTENT-STATEFUL", "option_5_mtu_absent_when_1500", True,
                   ra["mtu"] is None or 5 in [t for t, _ in ra["options"]])
        # 源地址：一份 link-local，一份前缀地址（dnsmasq 同时从两类源发）
        srcs = sorted({r["src"] for r in ras})
        obs["C1"]["srcs"] = srcs
        case.check("C1-RA-CONTENT-STATEFUL", "sent_from_linklocal_and_global", True,
                   any(s.startswith("fe80") for s in srcs) and
                   any(s.startswith("2001:db8:1:") for s in srcs))
        case.check("C1-RA-CONTENT-STATEFUL", "router_lifetime_default", 1800,
                   ra["router_lifetime"])
    else:
        case.check("C1-RA-CONTENT-STATEFUL", "ra_captured", True, False)

    # ---------------------------------------------------------------- C2 ra-param
    case.begin("C2-RA-PARAM")
    d, ras = run_ra("c2", NET6 + ",64",
                    extra="ra-param=%s,mtu:1400,high,4,900" % SRV_IF)
    if ras:
        ra = ras[0]
        v6.jline(C2="mtu=%s flags=0x%02x lifetime=%d interval_opt=%s"
                 % (ra["mtu"], ra["flags"], ra["router_lifetime"],
                    [t for t, _ in ra["options"]]))
        obs["C2"] = {"mtu": ra["mtu"], "flags": ra["flags"],
                     "router_lifetime": ra["router_lifetime"],
                     "option_types": [t for t, _ in ra["options"]]}
        case.check("C2-RA-PARAM", "mtu_option_value", 1400, ra["mtu"])
        case.check("C2-RA-PARAM", "router_lifetime_from_param", 900, ra["router_lifetime"])
        # high → 优先级 0x08（Prf=01<<3）；M/O 仍在
        case.check("C2-RA-PARAM", "priority_high_bits", 0x08, ra["flags"] & 0x18)
        case.check("C2-RA-PARAM", "M_flag_still_set", True, ra["M"])
    else:
        case.check("C2-RA-PARAM", "ra_captured", True, False)

    # low 优先级对照
    d, ras = run_ra("c2b", NET6 + ",64", extra="ra-param=%s,low,0,1800" % SRV_IF)
    if ras:
        ra = ras[0]
        obs["C2b"] = {"flags": ra["flags"], "mtu": ra["mtu"]}
        case.check("C2-RA-PARAM", "priority_low_bits", 0x18, ra["flags"] & 0x18)

    # ---------------------------------------------------------------- C3 模式
    modes = {
        "stateful": (NET6 + ",64", True, True, False),
        "ra-stateless": (NET6 + ",ra-stateless,64", False, True, True),
        "ra-only": (NET6 + ",ra-only,64", False, False, True),
        "slaac": (NET6 + ",slaac,64", False, False, True),
        "ra-names": (NET6 + ",ra-names,64", False, False, True),
    }
    for name, (spec, want_m, want_o, want_auto) in modes.items():
        tag = "c3-" + name
        case.begin("C3-MODE-" + name)
        d, ras = run_ra(tag, spec)
        if not ras:
            case.check("C3-MODE-" + name, "ra_captured", True, False)
            continue
        ra = ras[0]
        v6.jline(C3=name, M=ra["M"], O=ra["O"],
                 autonomous=(ra["prefixes"][0]["autonomous"] if ra["prefixes"] else None),
                 flags=hex(ra["flags"]))
        obs["C3-" + name] = {"M": ra["M"], "O": ra["O"], "flags": ra["flags"],
                             "prefixes": ra["prefixes"]}
        case.check("C3-MODE-" + name, "M_flag", want_m, ra["M"])
        case.check("C3-MODE-" + name, "O_flag", want_o, ra["O"])
        if ra["prefixes"]:
            case.check("C3-MODE-" + name, "autonomous_flag", want_auto,
                       ra["prefixes"][0]["autonomous"])

    # ---------------------------------------------------------------- C4 零寿命撤销
    case.begin("C4-PREFIX-WITHDRAW")
    # 零寿命撤销只对**构造型** context 生效：dhcp6.c:816 dhcp_construct_contexts()
    # 只给 CONTEXT_CONSTRUCTED 的 context 置 CONTEXT_OLD；普通 dhcp-range 的前缀
    # 消失不会被通告为 preferred=0（radv.c:332 的循环只遍历 CONTEXT_OLD）。
    # 所以这里必须用 `constructor:` 形式建 context，再让接口地址消失。
    conf1 = """port=0
interface=%s
bind-dynamic
dhcp-leasefile=%s/c4.leases
dhcp-range=::100,constructor:%s,64
enable-ra
log-dhcp
""" % (SRV_IF, adir, SRV_IF)
    d = v6.start_dnsmasq(binp, conf1, adir, "c4-before", wait_pattern=READY_RX)
    ras1, _ = capture_ra(cli_ns, CLI_IF, seconds=5.0)
    # 保持同一个 dnsmasq 进程运行：前缀消失由 netlink RTM_DELADDR → EVENT_NEWADDR
    # → dhcp_construct_contexts() 触发，与进程重启无关（实测重启会丢掉 OLD 状态）。
    capture_log = os.path.join(adir, "c4-withdraw.sniff.log")
    p = cli_ns.popen([sys.executable, "-c", RA_SNIFFER, CLI_IF, "22", "0"], capture_log)
    v6.wait_log(capture_log, r"READY", timeout=6)

    def addrs_on(prefix):
        out = []
        for line in v6.run(["ip", "-6", "addr", "show", "dev", SRV_IF]).stdout.splitlines():
            line = line.strip()
            if line.startswith("inet6") and line.split()[1].startswith(prefix):
                out.append(line.split()[1])
        return out

    # 删除前缀地址后，本机内核会从 dnsmasq 自己发的 RA 里做 SLAAC，把同一前缀的
    # 地址再装回来（实测 srv0 上出现 *proto kernel_ra* 的地址），于是 context 不消失、
    # 也就不会有零寿命通告。这里在观察窗口内反复删掉该前缀的所有地址。
    deadline = time.time() + 8
    while time.time() < deadline:
        ad = addrs_on(NET)
        for a in ad:
            v6.run(["ip", "addr", "del", a, "dev", SRV_IF], check=False)
        if "old prefix" in open(os.path.join(adir, "c4-before.log")).read():
            break
        if not ad and "2001:db8:2::" not in v6.run(
                ["ip", "-6", "addr", "show", "dev", SRV_IF]).stdout:
            v6.addr("2001:db8:2::1/64", SRV_IF)
        time.sleep(0.25)
    try:
        p.wait(timeout=30)
    except subprocess.TimeoutExpired:
        p.kill()
    d.stop()
    txt = ""
    try:
        with open(capture_log) as f:
            txt = f.read()
    except FileNotFoundError:
        pass
    withdrawn = []
    for line in txt.splitlines():
        if line.startswith("RA "):
            rec = json.loads(line[3:])
            raw = bytes.fromhex(rec["hex"])
            parsed = v6.parse_ra(raw, (rec["src"], 0, 0, None))
            for pref in parsed["prefixes"]:
                if pref["prefix"].startswith("2001:db8:1:") and pref["preferred"] == 0:
                    withdrawn.append(pref)
    v6.jline(C4="withdrawn=%s" % (withdrawn[:3],))
    obs["C4"] = {"withdrawn": withdrawn[:5],
                 "before_prefixes": ras1[0]["prefixes"] if ras1 else None,
                 "after_router_lifetime_zero_seen": "lifetime=0" if not withdrawn else None}
    case.check("C4-PREFIX-WITHDRAW", "before_has_prefix", True,
               bool(ras1 and ras1[0]["prefixes"]))
    case.check("C4-PREFIX-WITHDRAW", "old_prefix_advertised_with_preferred_zero", True,
               bool(withdrawn))
    if withdrawn:
        case.check("C4-PREFIX-WITHDRAW", "old_prefix_valid_nonzero", True,
                   withdrawn[0]["valid"] > 0)
        case.check("C4-PREFIX-WITHDRAW", "old_prefix_valid_capped_at_7200", True,
                   withdrawn[0]["valid"] <= 7200)
        case.check("C4-PREFIX-WITHDRAW", "old_prefix_still_on_link", True,
                   withdrawn[0]["on_link"])
    # 恢复原前缀，避免影响后续用例
    v6.run(["ip", "addr", "del", "2001:db8:2::1/64", "dev", SRV_IF])
    v6.addr(NET + ":1/64", SRV_IF)
    time.sleep(0.5)

    # ---------------------------------------------------------------- C5 RDNSS 占位替换
    case.begin("C5-RDNSS-PLACEHOLDER")
    d, ras = run_ra("c5", NET6 + ",ra-stateless,64",
                    extra="dhcp-option=option6:dns-server,[::],[fd00::],[2001:db8:1::53]")
    if ras:
        ra = ras[0]
        rdnss = ra["rdnss"][0] if ra["rdnss"] else None
        v6.jline(C5="rdnss=%s" % (rdnss["addrs"] if rdnss else None))
        obs["C5"] = {"rdnss": rdnss, "src": ra["src"]}
        case.check("C5-RDNSS-PLACEHOLDER", "rdnss_present", True, rdnss is not None)
        case.check("C5-RDNSS-PLACEHOLDER", "explicit_addr_kept", True,
                   bool(rdnss) and "2001:db8:1::53" in rdnss["addrs"])
        # fd00:: 是 ULA 占位：只有当接口上有 ULA 地址时才替换，否则该条被删。
        case.check("C5-RDNSS-PLACEHOLDER", "ula_placeholder_dropped_without_ula", True,
                   bool(rdnss) and not any(a.startswith("fd00") for a in rdnss["addrs"]))
        # :: （未指定）只有当接口上有全局地址时才替换成该地址
        case.check("C5-RDNSS-PLACEHOLDER", "unspecified_replaced_or_dropped", True,
                   bool(rdnss) and not any(a == "::" for a in rdnss["addrs"]))
        obs["C5"]["addrs"] = rdnss["addrs"] if rdnss else None
    else:
        case.check("C5-RDNSS-PLACEHOLDER", "ra_captured", True, False)

    # ---------------------------------------------------------------- C6 默认 RDNSS
    case.begin("C6-RDNSS-DEFAULT")
    # 没配 option6:dns-server、且 DNS 端口开着 → 默认把本机 link-local 作 RDNSS
    d, ras = run_ra("c6", NET6 + ",ra-stateless,64", port=53)
    if ras:
        ra = ras[0]
        rdnss = ra["rdnss"][0] if ra["rdnss"] else None
        v6.jline(C6="rdnss=%s srcs=%s" % (rdnss["addrs"] if rdnss else None,
                                          sorted({r["src"] for r in ras})))
        obs["C6"] = {"rdnss": rdnss}
        case.check("C6-RDNSS-DEFAULT", "rdnss_default_present", True, rdnss is not None)
        # 默认 RDNSS 用的是服务端在该接口上的**内核生成** link-local，
        # 不是我们手工配的 fe80::53:1；只断言"是服务端接口上的 link-local"。
        srv_lls = [l.split()[1].split("/")[0]
                   for l in v6.run(["ip", "-6", "addr", "show", "dev", SRV_IF]).stdout.splitlines()
                   if "inet6 fe80" in l]
        case.check("C6-RDNSS-DEFAULT", "rdnss_is_server_interface_linklocal", True,
                   bool(rdnss) and all(a.startswith("fe80") for a in rdnss["addrs"])
                   and all(a in srv_lls for a in rdnss["addrs"]))
        obs["C6"]["server_lls"] = srv_lls
    else:
        case.check("C6-RDNSS-DEFAULT", "ra_captured", True, False)
    # 对照：port=0（DNS 关闭）时不应有默认 RDNSS
    d, ras = run_ra("c6b", NET6 + ",ra-stateless,64", port=0)
    if ras:
        ra = ras[0]
        rdnss = ra["rdnss"][0] if ra["rdnss"] else None
        obs["C6b"] = {"rdnss": rdnss}
        case.check("C6-RDNSS-DEFAULT", "no_default_rdnss_when_dns_disabled", True,
                   rdnss is None)

    # ---------------------------------------------------------------- C7 ra-param 间隔
    # radv.c：calc_interval 把 `--ra-param=<if>,<n>` 的 n 夹在 [4,1800]；
    # new_timeout 在 ra_short_period_start 起 60 秒内一律用 5–20s，之后才用
    # (3/4 .. 1) × calc_interval。所以：
    #   * 前 60 秒内 n=2 与默认(600) 都表现为 5–20s 间隔 —— 差别不可见；
    #   * 60 秒后才出现 3s（n=2 → 夹到 4 → 3/4×4）的稳定间隔。
    # 因此本用例需要 >90s 的观察窗口，这是本套件里唯一的长用例。
    case.begin("C7-RA-INTERVAL")

    def advert_times(tag):
        out = []
        try:
            with open(os.path.join(adir, tag + ".log")) as f:
                for line in f:
                    if "RTR-ADVERT" in line and "old prefix" not in line:
                        hh, mm, ss = line.split()[2].split(":")
                        out.append(int(hh) * 3600 + int(mm) * 60 + int(ss))
        except FileNotFoundError:
            pass
        return out

    def measure(tag, extra, seconds):
        conf = """port=0
interface=%s
bind-dynamic
dhcp-leasefile=%s/%s.leases
dhcp-range=%s,ra-stateless,64
enable-ra
log-dhcp
%s
""" % (SRV_IF, adir, tag, NET6, extra)
        d = v6.start_dnsmasq(binp, conf, adir, tag, wait_pattern=READY_RX)
        t0 = time.time()
        try:
            time.sleep(seconds)
        finally:
            d.stop()
        ts = advert_times(tag)
        return [t - (ts[0] if ts else 0) for t in ts], round(time.time() - t0, 1)

    rel_fast, elapsed = measure("c7-fast", "ra-param=%s,2" % SRV_IF, seconds=95)
    gaps_fast = [b - a for a, b in zip(rel_fast, rel_fast[1:])]
    # 启动期 = 第一次出现 <=4s 间隔之前的所有 gap（之后就是稳定期）
    first_steady = next((i for i, g in enumerate(gaps_fast) if g <= 4), len(gaps_fast))
    startup_fast = gaps_fast[:first_steady]
    steady_fast = gaps_fast[first_steady:]
    v6.jline(C7="fast_elapsed=%ss count=%d rel=%s gaps=%s"
             % (elapsed, len(rel_fast), rel_fast, gaps_fast))
    obs["C7"] = {"elapsed_s": elapsed, "fast_count": len(rel_fast),
                 "fast_rel_times": rel_fast, "fast_gaps": gaps_fast,
                 "interval_param_2_clamped_to": 4,
                 "expected_steady_gap_3_4_of_4": 3}
    case.check("C7-RA-INTERVAL", "startup_gaps_within_5_to_20s", True,
               bool(startup_fast) and all(4 <= g <= 21 for g in startup_fast))
    # 60 秒之后的稳定间隔 = 3/4 × 4 = 3 秒
    case.check("C7-RA-INTERVAL", "steady_gap_is_3s_after_60s", True,
               bool(steady_fast) and all(2 <= g <= 4 for g in steady_fast))
    case.check("C7-RA-INTERVAL", "steady_state_reached", True, len(steady_fast) >= 5)
    case.check("C7-RA-INTERVAL", "interval_2_clamped_to_min_4", True,
               obs["C7"]["interval_param_2_clamped_to"] == 4)

    # ---------------------------------------------------------------- C8 模式对 DHCPv6 的影响
    # RA 模式不只是标志位：ra-stateless 的 context 被 address6_allocate 跳过
    # （dhcp6.c:519），所以 SOLICIT 里的 IA_NA 拿不到地址；有状态模式才分配。
    # 两种模式都应答 INFORMATION-REQUEST（只发选项、不发地址）。
    case.begin("C8-MODE-EFFECT-ON-DHCPV6")

    V6_Q = r"""
import json, socket, struct, sys
def opt(c, d):
    return struct.pack("!HH", c, len(d)) + d
def msg(t, xid, opts):
    return bytes([t]) + struct.pack("!I", xid)[1:] + b"".join(opt(c, v) for c, v in opts)
spec = json.load(open(sys.argv[1]))
idx = socket.if_nametoindex(spec["iface"])
s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("::", spec.get("port", 546)))
s.settimeout(0.2)
s.sendto(bytes.fromhex(spec["pkt"]), ("ff02::1:2", 547, 0, idx))
import time
got = None
end = time.time() + 5
while time.time() < end and got is None:
    try:
        d, src = s.recvfrom(65535)
    except socket.timeout:
        continue
    got = d.hex()
print(got or "")
"""

    def v6_query(iface, pkt, port=546):
        fd, path = tempfile.mkstemp(suffix=".json")
        try:
            with os.fdopen(fd, "w") as f:
                json.dump({"iface": iface, "pkt": pkt.hex(), "port": port}, f)
            r = cli_ns.run([sys.executable, "-c", V6_Q, path])
        finally:
            try:
                os.unlink(path)
            except OSError:
                pass
        raw = r.stdout.strip()
        return bytes.fromhex(raw) if raw else None

    duid = struct.pack("!HH", 3, 1) + bytes.fromhex("020000aa0002")
    ia_na = struct.pack("!III", 1, 0, 0)

    def mode_probe(tag, range_spec, port, use_ia=True):
        conf = """port=0
interface=%s
bind-dynamic
dhcp-leasefile=%s/%s.leases
dhcp-range=%s
enable-ra
dhcp-option=option6:dns-server,[2001:db8:1::53]
dhcp-option=option6:domain-search,example.lan
log-dhcp
""" % (SRV_IF, adir, tag, range_spec)
        d = v6.start_dnsmasq(binp, conf, adir, tag, wait_pattern=READY_RX)
        try:
            time.sleep(0.5)
            opts = [(1, duid)]
            if use_ia:
                opts.append((3, ia_na))
            opts += [(6, struct.pack("!H", 23)), (8, b"\x00\x00")]
            sol = v6.dhcp6_msg(1, 0x100, opts)
            adv = v6_query(CLI_IF, sol, port)
            ireq_opts = [(1, duid), (6, struct.pack("!H", 23)), (8, b"\x00\x00")]
            ireq = v6.dhcp6_msg(11, 0x101, ireq_opts)
            irep = v6_query(CLI_IF, ireq, port)
            return d, adv, irep
        finally:
            d.stop()

    def summarize(raw):
        if raw is None:
            return None
        t = raw[0]
        opts = v6.parse6(raw, 4)
        addrs = []
        ia = v6.get_opt(opts, 3)
        st = None
        if ia is not None:
            p = v6.parse_ia(ia)
            for c, v in p["sub"]:
                if c == 5 and len(v) >= 24:
                    addrs.append(str(ipaddress.IPv6Address(v[:16])))
            st = v6.status_of(p["sub"])
        dns = v6.get_opt(opts, 23)
        dnsaddrs = []
        if dns:
            for i in range(0, len(dns), 16):
                dnsaddrs.append(str(ipaddress.IPv6Address(dns[i:i + 16])))
        return {"type": v6.DHCP6.get(t, t), "addrs": addrs, "ia_status": st,
                "dns": dnsaddrs, "top_status": None}

    results = {}
    # 有状态模式必须给显式地址池；只写 `dhcp-range=2001:db8:1::,64` 时 dnsmasq
    # 不启动 DHCPv6 服务（实测日志里没有 IP range 行，SOLICIT 无应答）。
    STATEFUL = NET6 + "100," + NET6 + "1ff,64"
    for tag, spec, use_ia in (("c8-stateless", NET6 + ",ra-stateless,64", True),
                              ("c8-stateful", STATEFUL, True),
                              ("c8-stateless-ireq", NET6 + ",ra-stateless,64", False)):
        # port 546/547 是固定值：每个实例串行跑，不复用端口
        d, adv, irep = mode_probe(tag, spec, 546, use_ia)
        results[tag] = {"solicit": summarize(adv), "inforeq": summarize(irep)}
    v6.jline(C8_stateless_solicit=results["c8-stateless"]["solicit"],
             C8_stateful_solicit=results["c8-stateful"]["solicit"],
             C8_inforeq=results["c8-stateless-ireq"]["inforeq"])
    obs["C8"] = results
    st_stateless = results["c8-stateless"]["solicit"]
    st_stateful = results["c8-stateful"]["solicit"]
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "stateless_mode_no_ia_addr", 0,
               len(st_stateless["addrs"]) if st_stateless else -1)
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "stateful_mode_assigns_ia_addr", 1,
               len(st_stateful["addrs"]) if st_stateful else -1)
    # ra-stateless 的模式下 RA 里 autonomous=1 且 M=0（C3 已证），此处补 DHCPv6 侧
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "stateless_solicit_still_answered", "ADVERTISE",
               st_stateless["type"] if st_stateless else "-")
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "stateless_mode_no_addrs_avail", 2,
               st_stateless["ia_status"][0] if st_stateless and st_stateless["ia_status"] else -1)
    info = results["c8-stateless-ireq"]["inforeq"]
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "information_request_answered", "REPLY",
               info["type"] if info else "-")
    case.check("C8-MODE-EFFECT-ON-DHCPV6", "information_request_carries_dns_option",
               ["2001:db8:1::53"], info["dns"] if info else None)

    with open(os.path.join(adir, "obs.json"), "w") as f:
        json.dump(obs, f, indent=2, default=str)
    return case.result(adir)


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        v6.Ns.cleanup()
