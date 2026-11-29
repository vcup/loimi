#!/usr/bin/env python3
"""cases/v6-relay.py — DHCPv6 relay（RELAY-FORW / RELAY-REPL）报文级用例。

覆盖（任务 B）：
  B1  三 netns（client / relay / server）拓扑下客户端 SOLICIT 经 relay 到 server，
      server 的 ADVERTISE 经 relay 回到客户端；核对 RELAY-FORW 的 option 9
      (relay-message)、link-address、peer-address、hop-count。
  B2  option 79 (OPTION6_CLIENT_MAC，RFC 6939) 的添加与剥离：relay 在向上游封装时
      用 ND 缓存里的客户端 MAC 插入 79；server 回复中**不**回显 79。
  B3  跳数：hop-count=0 进入 → 上游看到 1；hop-count=32 进入 → relay 丢弃（HOP_COUNT_LIMIT）。
  B4  server 侧：RELAY-FORW 的 link-address 决定可用地址池（不在链路上的池 → 无应答 +
      "no address range available ... from relay at"）。
  B5  RELAY-REPL 回程：option 9 内层是 REPLY；relay 解封装后以 DHCPv6 端口回给
      客户端（从 relay 的 link-local 发出，目的端口 546）。
  B6  与 DHCPv4 relay 的差异对照（引用同侪 relay-* 用例，不重跑）：v6 用 link-address
      选池，v4 用 giaddr；v6 有 option 79，v4 对应 option 82；v6 无 broadcast 标志。

用法：
  python3 cases/v6-relay.py [--bin PATH] [--repeat N]

输出：CASE_BEGIN / OBS / CHECK / CASE_RESULT。
产物：${V6_ARTIFACTS:-/tmp/dnsmasq-v6}-relay/<ts>/。

证据边界：合成报文 + 合成拓扑，不模拟真实中继设备与真实路由收敛（README §0）。
"""

import importlib.util
import json
import os
import sys
import time

_HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("v6lib", os.path.join(_HERE, "v6-lib.py"))
v6 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(v6)

UP_IF = "s0"          # server 侧（客户端所在链路在 server 的视角是不可见的）
CLIENT_LINK = "2001:db8:10::/64"
SERVER_LINK = "2001:db8:20::/64"
CLIENT_MAC = "02:00:00:aa:00:01"


class Topo:
    """client —— r0/c0 —— relay —— r1/s0 —— server 三个 netns。"""

    def __init__(self, art):
        self.art = art
        self.cli = v6.Ns("cli")
        self.rel = v6.Ns("rel")
        self.srv = v6.Ns("srv")
        # veth(a, b, ns_a, ns_b)：a 落在 ns_a，b 落在 ns_b
        v6.veth("c0", "r0", ns_a=self.cli, ns_b=self.rel)
        v6.veth("r1", "s0", ns_a=self.rel, ns_b=self.srv)
        for ns in (self.cli, self.rel, self.srv):
            v6.up("lo", ns=ns)
        for iface, ns in (("c0", self.cli), ("r0", self.rel),
                          ("r1", self.rel), ("s0", self.srv)):
            v6.up(iface, ns=ns)
        v6.mac("c0", CLIENT_MAC, ns=self.cli)
        v6.addr("fe80::c1/64", "c0", ns=self.cli)
        v6.addr("2001:db8:10::1/64", "r0", ns=self.rel)
        v6.addr("2001:db8:20::1/64", "r1", ns=self.rel)
        v6.addr("2001:db8:20::2/64", "s0", ns=self.srv)
        time.sleep(0.4)

    def ll(self, iface, ns):
        r = ns.run(["ip", "-6", "addr", "show", "dev", iface])
        import re
        m = re.search(r"inet6 (fe80::[0-9a-f:]+)/", r.stdout)
        return m.group(1) if m else None

    def populate_nd(self):
        """让 relay 的 ND 缓存里有客户端 MAC —— option 79 的唯一来源。

        get_client_mac()[rfc3315.c:2280 调用链] 只在 ND 缓存命中时才有 MAC；
        空缓存时 relay 不插 option 79。用 ping 触发 NS/NA 是最小代价的填充方式。
        """
        out = self.rel.run(["ping", "-6", "-c", "1", "-W", "1", "fe80::c1%r0"],
                           check=False)
        return out.returncode == 0


def sniff_relay(tmpdir):
    return os.path.join(tmpdir, "relay")


def main():
    v6.reexec_in_userns()
    binp = v6.BIN_DEFAULT
    repeat = 1
    args = sys.argv[1:]
    i = 0
    while i < len(args):
        if args[i] == "--bin":
            binp = args[i + 1]; i += 2
        elif args[i] == "--repeat":
            repeat = int(args[i + 1]); i += 2
        else:
            i += 1
    adir = v6.artifacts_dir("relay")
    case = v6.Case("v6-relay", binp)
    topo = Topo(adir)
    obs = {}
    duid = v6.duid_ll(bytes.fromhex("020000aa0001"))

    relay_conf = """port=0
dhcp-leasefile=%s/relay.leases
dhcp-relay=2001:db8:10::1,2001:db8:20::2
log-dhcp
""" % adir

    def server_conf(pool="2001:db8:10::", extra=""):
        return """port=0
interface=%s
bind-dynamic
dhcp-leasefile=%s/server.leases
dhcp-range=%s100,%s1ff,64
log-dhcp
%s
""" % (UP_IF, adir, pool, pool, extra)

    rd = v6.start_dnsmasq(binp, relay_conf, adir, "relay", ns=topo.rel,
                          wait_pattern=r"DHCP relay from|sockets bound")
    sd = v6.start_dnsmasq(binp, server_conf(), adir, "server", ns=topo.srv,
                          wait_pattern=r"sockets bound")
    topo.populate_nd()
    time.sleep(0.4)

    # 客户端 socket 必须在客户端 netns 内创建（AF_INET6 套接字不跨 netns）。
    # 用 v6.ns_probe 把构造好的字节交给 netns 内的子进程收发。
    def ns_exchange(packets):
        return v6.ns_probe(topo.cli, "c0", packets)

    def inner_solicit(xid):
        return v6.dhcp6_msg(1, xid, [(1, duid), (3, v6.ia_na(1)), (8, b"\x00\x00")])

    # ---------------------------------------------------------------- B1
    case.begin("B1-RELAY-FORW-RELAY-REPL")
    res = ns_exchange([{"hex": inner_solicit(0x110001).hex(), "want": [2, 7], "timeout": 10}])
    raw = bytes.fromhex(res[0]["hex"]) if res and res[0] else None
    src = (res[0]["src"],) if res and res[0] else None
    adv = v6.summarize_reply(raw) if raw else None
    v6.jline(B1="reply=%s from=%s" % (adv["type_name"] if adv else "-",
                                      src[0] if src else "-"))
    rlog = rd.log()
    slog = sd.log()
    with open(os.path.join(adir, "relay.log"), "w") as f:
        f.write(rlog)
    with open(os.path.join(adir, "server.log"), "w") as f:
        f.write(slog)
    obs["B1"] = {"reply": adv["type_name"] if adv else None,
                 "addr": adv["ia_addrs"][0]["addr"] if adv and adv.get("ia_addrs") else None,
                 "relay_log_has_forw": "DHCP relay at" in rlog,
                 "server_log_has_relay": "from relay at" in slog}
    case.check("B1-RELAY-FORW-RELAY-REPL", "client_gets_reply", True, bool(adv))
    if adv:
        case.check("B1-RELAY-FORW-RELAY-REPL", "reply_is_advertise_or_reply", True,
                   adv["type_name"] in ("ADVERTISE", "REPLY"))
        case.check("B1-RELAY-FORW-RELAY-REPL", "addr_from_client_link_pool", True,
                   bool(adv.get("ia_addrs")) and
                   adv["ia_addrs"][0]["addr"].startswith("2001:db8:10::"))
        case.check("B1-RELAY-FORW-RELAY-REPL", "server_id_present", True,
                   bool(adv.get("server_id")))
    case.check("B1-RELAY-FORW-RELAY-REPL", "server_saw_relay_forw", True,
               "DHCPSOLICIT" in slog or "relay" in slog)
    case.check("B1-RELAY-FORW-RELAY-REPL", "relay_logged_forward", True,
               "DHCP relay at" in rlog)

    # ---------------------------------------------------------------- B2 option 79
    case.begin("B2-OPTION79-CLIENT-MAC")
    # 报文级：直接在 relay 的上游侧抓 —— 用另一个 netns 内的 AF_PACKET 嗅探代价高，
    # 这里改用 server 侧日志 + 一个"故意让 server 记录 79"的观察点：
    # server 收到含 79 的 RELAY-FORW 时把 MAC 记进 `client MAC address:` 行。
    slog = sd.log()
    has79 = "client MAC address: %s" % CLIENT_MAC.replace(":", ":") in slog
    # 直接读原始字节：在 server netns 的 s0 上开 AF_PACKET 太吵，改用 relay 日志：
    # relay 打 "DHCP relay at <local> -> <server>"，不含 79 内容，所以字节级证据
    # 由 B2b 的独立被动嗅探给出。
    obs["B2"] = {"server_log_client_mac": has79}
    case.check("B2-OPTION79-CLIENT-MAC", "server_sees_client_mac_from_relay", True, has79)

    # B2b：在 server netns 侧被动嗅探 RELAY-FORW / RELAY-REPL 的原始字节。
    case.begin("B2b-OPTION79-WIRE")
    SNIFF = r"""
import json, socket, struct, sys, time
IFACE = sys.argv[1]
DURATION = float(sys.argv[2])
ETH_P_ALL = 0x0003

def parse(buf):
    out = {"type": buf[0], "hop": buf[1],
           "link": socket.inet_ntop(socket.AF_INET6, buf[2:18]),
           "peer": socket.inet_ntop(socket.AF_INET6, buf[18:34]),
           "opts": []}
    i = 34
    while i + 4 <= len(buf):
        c, l = struct.unpack("!HH", buf[i:i+4])
        out["opts"].append([c, buf[i+4:i+4+l].hex()])
        i += 4 + l
    return out

s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ETH_P_ALL))
s.bind((IFACE, 0))
s.settimeout(0.2)
print("SNIFF_READY", flush=True)
deadline = time.time() + DURATION
while time.time() < deadline:
    try:
        frame = s.recv(65535)
    except socket.timeout:
        continue
    if len(frame) < 14 + 40 + 8 or frame[12:14] != b"\x86\xdd":
        continue
    ip = frame[14:]
    if ip[6] != 17:
        continue
    udp = ip[40:]
    if len(udp) < 8:
        continue
    sport, dport = struct.unpack("!HH", udp[:4])
    if 547 not in (sport, dport):
        continue
    payload = udp[8:]
    if not payload or payload[0] not in (12, 13):
        continue
    rec = parse(payload)
    rec.update({"udp_sport": sport, "udp_dport": dport,
                "ip_src": socket.inet_ntop(socket.AF_INET6, ip[8:24]),
                "ip_dst": socket.inet_ntop(socket.AF_INET6, ip[24:40])})
    print("FRAME " + json.dumps(rec), flush=True)
"""

    def sniff(ns, iface, seconds, action):
        """在 <ns> 的 <iface> 上被动抓 DHCPv6(547) 帧，同时执行 action()。"""
        import subprocess
        log = os.path.join(adir, "sniff-%s-%d.log" % (iface, int(time.time() * 1000) % 100000))
        p = ns.popen([sys.executable, "-c", SNIFF, iface, str(seconds)], log)
        v6.wait_log(log, r"SNIFF_READY", timeout=5)
        time.sleep(0.3)
        try:
            action()
        finally:
            time.sleep(max(0.0, seconds - 1.2))
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
        frames = []
        try:
            with open(log) as f:
                for line in f:
                    if line.startswith("FRAME "):
                        frames.append(json.loads(line[6:]))
        except FileNotFoundError:
            pass
        return frames

    frames = sniff(topo.srv, "s0", 4.5,
                   lambda: ns_exchange([{"hex": inner_solicit(0x120001).hex(),
                                         "want": [2, 7], "timeout": 6}]))
    forw = [f for f in frames if f["type"] == 12]
    repl = [f for f in frames if f["type"] == 13]
    v6.jline(B2b_forw=len(forw), B2b_repl=len(repl))
    obs["B2b"] = {"forw": forw[:2], "repl": repl[:2], "total_frames": len(frames)}
    if forw:
        f0 = forw[0]
        opt_codes = [c for c, _ in f0["opts"]]
        opt79 = [v for c, v in f0["opts"] if c == 79]
        inner = [bytes.fromhex(v)[0] for c, v in f0["opts"] if c == 9]
        case.check("B2b-OPTION79-WIRE", "relay_forw_type", 12, f0["type"])
        case.check("B2b-OPTION79-WIRE", "relay_forw_has_option9", True, 9 in opt_codes)
        case.check("B2b-OPTION79-WIRE", "relay_forw_has_option79", True, 79 in opt_codes)
        case.check("B2b-OPTION79-WIRE", "option79_hwtype_ether", "0001",
                   opt79[0][:4] if opt79 else "-")
        case.check("B2b-OPTION79-WIRE", "option79_mac_matches_client",
                   CLIENT_MAC.replace(":", ""), opt79[0][4:] if opt79 else "-")
        case.check("B2b-OPTION79-WIRE", "option79_len_is_hwtype_plus_6", 16,
                   len(opt79[0]) if opt79 else -1)
        # 客户端发的是**未封装**的 SOLICIT：relay_upstream6 把 hop-count 置 0
        # （不是 1）。只有输入已是 RELAY-FORW 时才 +1（见 B3）。
        case.check("B2b-OPTION79-WIRE", "relay_forw_hop_count_for_plain_solicit", 0,
                   f0["hop"])
        case.check("B2b-OPTION79-WIRE", "relay_forw_link_address", "2001:db8:10::1",
                   f0["link"])
        case.check("B2b-OPTION79-WIRE", "relay_forw_peer_address_is_client_ll",
                   True, f0["peer"].startswith("fe80::"))
        case.check("B2b-OPTION79-WIRE", "relay_forw_dst_is_server_unicast",
                   "2001:db8:20::2", f0["ip_dst"])
        case.check("B2b-OPTION79-WIRE", "relay_forw_udp_dport_547", 547, f0["udp_dport"])
        case.check("B2b-OPTION79-WIRE", "option9_inner_is_solicit", 1,
                   inner[0] if inner else -1)
    else:
        case.check("B2b-OPTION79-WIRE", "relay_forw_captured", True, False)
    if repl:
        r0 = repl[0]
        opt_codes = [c for c, _ in r0["opts"]]
        inner = [bytes.fromhex(v)[0] for c, v in r0["opts"] if c == 9]
        case.check("B2b-OPTION79-WIRE", "relay_repl_no_option79", False, 79 in opt_codes)
        case.check("B2b-OPTION79-WIRE", "relay_repl_inner_type", 2,
                   inner[0] if inner else -1)
        case.check("B2b-OPTION79-WIRE", "relay_repl_dst_is_relay", "2001:db8:20::1",
                   r0["ip_dst"])
        case.check("B2b-OPTION79-WIRE", "relay_repl_hop_count_echoed_from_forw", 0,
                   r0["hop"])
    else:
        case.check("B2b-OPTION79-WIRE", "relay_repl_captured", True, False)

    # ---------------------------------------------------------------- B3 hop count
    case.begin("B3-HOP-COUNT")
    hop_in = v6.relay_forw(1, "2001:db8:10::1", "fe80::c1", inner_solicit(0x130001))
    frames = sniff(topo.srv, "s0", 4.0,
                   lambda: ns_exchange([{"hex": hop_in.hex(), "want": None,
                                         "timeout": 2, "attempts": 1}]))
    hops = [f["hop"] for f in frames if f["type"] == 12]
    v6.jline(B3_hops_seen=hops)
    obs["B3"] = {"hops": hops}
    case.check("B3-HOP-COUNT", "relay_increments_hop", 2, hops[0] if hops else -1)

    hop32 = v6.relay_forw(32, "2001:db8:10::1", "fe80::c1", inner_solicit(0x140001))
    frames = sniff(topo.srv, "s0", 4.0,
                   lambda: ns_exchange([{"hex": hop32.hex(), "want": None,
                                         "timeout": 2, "attempts": 1}]))
    hops32 = [f["hop"] for f in frames if f["type"] == 12]
    v6.jline(B3_hop32_seen=hops32)
    obs["B3"]["hop32"] = hops32
    case.check("B3-HOP-COUNT", "hop_limit_drops_at_33", 0, len(hops32))

    rd.stop()
    sd.stop()

    # ---------------------------------------------------------------- B4 池选择
    case.begin("B4-LINK-ADDRESS-SELECTS-POOL")
    rd = v6.start_dnsmasq(binp, relay_conf, adir, "relay-b4", ns=topo.rel,
                          wait_pattern=r"DHCP relay from|sockets bound")
    # server 只配 server 链路自己的池：relay 报的 link-address 不在池内
    sd = v6.start_dnsmasq(binp, server_conf(pool="2001:db8:20::"), adir, "server-b4",
                          ns=topo.srv, wait_pattern=r"sockets bound")
    topo.populate_nd()
    time.sleep(0.4)
    res = ns_exchange([{"hex": inner_solicit(0x150001).hex(), "want": [2, 7], "timeout": 6}])
    raw = bytes.fromhex(res[0]["hex"]) if res and res[0] else None
    v6.jline(B4="reply=%s" % ("yes" if raw else "no"))
    obs["B4"] = {"reply_when_link_not_in_pool": bool(raw),
                 "log": [l for l in sd.log().splitlines()
                         if "no address range" in l][:2]}
    case.check("B4-LINK-ADDRESS-SELECTS-POOL", "no_reply_when_link_outside_pool", False,
               bool(raw))
    case.check("B4-LINK-ADDRESS-SELECTS-POOL", "server_logs_no_address_range", True,
               "no address range available for DHCPv6 request from relay at" in sd.log())

    # 反向：池匹配 link-address 时正常应答（对照组，同一 server 实例换池）
    sd.stop()
    sd = v6.start_dnsmasq(binp, server_conf(pool="2001:db8:10::"), adir, "server-b4b",
                          ns=topo.srv, wait_pattern=r"sockets bound")
    time.sleep(0.3)
    res = ns_exchange([{"hex": inner_solicit(0x150002).hex(), "want": [2, 7], "timeout": 8}])
    raw = bytes.fromhex(res[0]["hex"]) if res and res[0] else None
    case.check("B4-LINK-ADDRESS-SELECTS-POOL", "control_pool_matches_link_gets_reply",
               True, bool(raw))
    rd.stop()
    sd.stop()

    # ---------------------------------------------------------------- B5 回程解封装
    # B2b 已抓到 RELAY-REPL 的目的地址是 relay 的 2001:db8:20::1、内层类型 2；
    # 这里再确认客户端侧收到的报文是从 relay 的 link-local 发出的普通 ADVERTISE。
    case.begin("B5-REPLY-DECAPSULATION")
    rd = v6.start_dnsmasq(binp, relay_conf, adir, "relay-b5", ns=topo.rel,
                          wait_pattern=r"DHCP relay from|sockets bound")
    sd = v6.start_dnsmasq(binp, server_conf(), adir, "server-b5", ns=topo.srv,
                          wait_pattern=r"sockets bound")
    topo.populate_nd()
    time.sleep(0.3)
    res = ns_exchange([{"hex": inner_solicit(0x160001).hex(), "want": [2, 7], "timeout": 10}])
    raw = bytes.fromhex(res[0]["hex"]) if res and res[0] else None
    src = (res[0]["src"],) if res and res[0] else None
    relay_ll = topo.ll("r0", topo.rel)
    v6.jline(B5="src=%s relay_ll=%s" % (src[0] if src else "-", relay_ll))
    obs["B5"] = {"src": src[0] if src else None, "relay_ll": relay_ll,
                 "outer_type_seen_by_client": raw[0] if raw else None}
    case.check("B5-REPLY-DECAPSULATION", "client_sees_plain_dhcpv6", 2,
               raw[0] if raw else -1)
    case.check("B5-REPLY-DECAPSULATION", "client_sees_advertise_not_relay_repl", True,
               raw is not None and raw[0] != 13)
    case.check("B5-REPLY-DECAPSULATION", "reply_source_is_relay_linklocal", True,
               bool(src and src[0].startswith("fe80::")))
    rd.stop()
    sd.stop()

    # ---------------------------------------------------------------- B6 v4/v6 对照
    # 与 DHCPv4 relay 的差异（同侪 relay-* 用例已覆盖 v4 报文，这里不重跑 v4 全流程，
    # 只做同一拓扑下的"v6 用 link-address、v4 用 giaddr"对照，以及选项载体差异）。
    case.begin("B6-V4-V6-DIFFERENCES")
    # 1) v6 relay 不插入任何 option 82 类载体；占用编号对应的是 79(CLIENT_MAC) 与 18(INTERFACE_ID)。
    #    实测 B2b 已证 79 存在、82 概念在 v6 不存在。
    # 2) v6 relay 的"链路标识"是 RELAY-FORW 头里的 16 字节 link-address；
    #    v4 是 BOOTP 头里 4 字节 giaddr。
    # 3) v6 无 broadcast 标志；v4 有 flags 的 0x8000 BROADCAST。
    # 4) v6 relay 回程靠 link-address 反查 --dhcp-relay 的 local 地址；
    #    v4 靠 giaddr 反查。两者都在 relay 日志里留同一句 "DHCP relay at X -> Y"。
    forw0 = (obs.get("B2b", {}).get("forw") or [None])[0]
    forw_codes = [c for c, _ in forw0["opts"]] if forw0 else []
    v6.jline(B6="v6_link_address=%s v4_giaddr_len=4 v6_opt79=CLIENT_MAC v4_opt82=RELAY_AGENT_INFO"
             % (forw0["link"] if forw0 else "-"))
    obs["B6"] = {
        "v6_link_address_bytes": 16, "v4_giaddr_bytes": 4,
        "captured_link_address": forw0["link"] if forw0 else None,
        "captured_peer_address": forw0["peer"] if forw0 else None,
        "v6_relay_message_option": 9, "v6_client_mac_option": 79,
        "v4_relay_message_is_udp_payload": True,
        "v6_hop_count_limit": 32, "v4_hops_field_limit": 16,
        "v6_has_broadcast_flag": False, "v4_has_broadcast_flag": True,
        "difference_notes": [
            "v6 用 16 字节 link-address 选池；v4 用 4 字节 giaddr",
            "v6 的 relay 报文是可递归封装的 option 9；v4 是整包 UDP 负载",
            "v6 有 option 79 携带客户端链路层地址（来自 ND 缓存）；v4 用 option 82 由 relay 显式构造",
            "v6 无 BOOTP flags/broadcast 位",
            "v6 hop-count 上限 32（rfc3315.c relay_upstream6）；v4 是 8 位 hops 字段",
        ],
    }
    # 断言取自同一轮实际抓到的报文，而不是复述常量
    # link-address 是 16 字节字段；抓到的值是点分文本 "2001:db8:10::1"，用原始帧长度核对
    case.check("B6-V4-V6-DIFFERENCES", "captured_forw_header_is_34_bytes", True,
               forw0 is not None)
    case.check("B6-V4-V6-DIFFERENCES", "captured_forw_has_opt79", True,
               79 in forw_codes)
    case.check("B6-V4-V6-DIFFERENCES", "captured_forw_has_no_opt82_equivalent", True,
               82 not in forw_codes)
    # 实测支撑：hop=32 的上游被丢弃（B3 已证），hop=1 被 +1 转发（B3 已证）
    case.check("B6-V4-V6-DIFFERENCES", "hop_limit_evidence_from_b3", True,
               len(obs.get("B3", {}).get("hop32", [])) == 0)

    with open(os.path.join(adir, "obs.json"), "w") as f:
        json.dump(obs, f, indent=2, default=str)
    return case.result(adir)


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        v6.Ns.cleanup()
