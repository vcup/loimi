#!/usr/bin/env python3
"""cases/v6-lib.py — v6-/ra-/dns- 用例共用的构建块（仅标准库）。

归属：task-7（DHCPv6 有状态/relay、RA、DNS 角色）。前缀 v6- 以避免与其他任务的
case 文件冲突；ra-/dns- 用例 import 本文件。

提供四组能力：
  1. 隔离与进程：userns 再执行、netns 持有进程、dnsmasq 启停、日志等待。
  2. DHCPv6 报文：选项编解码、客户端（UDP:546 + 组播加入）、IA_NA/IAADDR/Status。
  3. ICMPv6 RA：原始套接字收 RA、发 RS、按 option 解析。
  4. DNS 线格式：查询构造（含 OPT/EDNS0）、响应解析（含 EDE）、可插桩的上游
     fixture（记录上游实际收到的原始字节，可选择不回包/回 NXDOMAIN/带 SOA）。

证据边界（harness/dnsmasq/README.md §0）：合成报文只证明"这一份二进制 + 这个
内核 + 这份配置会这样应答"，不构成 RFC 合规判定。
"""

import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time

# ------------------------------------------------------------------ 构建身份

BIN_DEFAULT = "/tmp/dmsq-build/dnsmasq"


def sha256_file(path):
    import hashlib

    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def binary_info(path):
    sha = sha256_file(path)
    out = subprocess.run([path, "--version"], capture_output=True, text=True).stdout
    lines = [ln for ln in out.splitlines() if ln.strip()]
    return {
        "path": path,
        "sha256": sha,
        "bytes": os.path.getsize(path),
        "version": lines[0] if lines else "",
        "options": lines[1] if len(lines) > 1 else "",
    }


# ------------------------------------------------------------------ 隔离

def reexec_in_userns():
    """未在 user+net namespace 内则重新 exec 自身。

    默认 netns 无 CAP_NET_ADMIN/CAP_NET_RAW（README §4.1），veth、AF_PACKET、
    原始 ICMPv6 都会 EPERM。已在隔离内则直接返回。
    """
    if os.environ.get("DMSQ_IN_USERNS") == "1":
        return
    env = dict(os.environ, DMSQ_IN_USERNS="1")
    os.execvpe(
        "unshare",
        ["unshare", "-Urn", "--map-root-user", "--", sys.executable, os.path.abspath(sys.argv[0])]
        + sys.argv[1:],
        env,
    )


def run(cmd, check=True, timeout=30, input_text=None):
    p = subprocess.run(cmd, shell=isinstance(cmd, str), capture_output=True,
                       text=True, timeout=timeout, input=input_text)
    if check and p.returncode != 0:
        raise RuntimeError("命令失败 rc=%d: %s\nstdout=%s\nstderr=%s"
                           % (p.returncode, cmd, p.stdout, p.stderr))
    return p


# ------------------------------------------------------------------ netns 拓扑

class Ns:
    """一个持有 netns 的 `unshare -n -- sleep` 进程；命令用 nsenter 进入。"""

    _procs = []

    def __init__(self, name):
        self.name = name
        self.p = subprocess.Popen(["unshare", "-n", "--", "sleep", "100000"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        Ns._procs.append(self.p)
        for _ in range(200):
            if os.path.exists("/proc/%d/ns/net" % self.p.pid):
                break
            time.sleep(0.02)
        else:
            raise RuntimeError("netns %s 未就绪" % name)

    def run(self, cmd, check=True):
        argv = cmd if isinstance(cmd, list) else ["sh", "-c", cmd]
        return run(["nsenter", "-t", str(self.p.pid), "-n", "--"] + argv, check=check)

    def popen(self, argv, logpath):
        f = open(logpath, "ab")
        p = subprocess.Popen(["nsenter", "-t", str(self.p.pid), "-n", "--"] + argv,
                             stdout=f, stderr=subprocess.STDOUT)
        p._logfh = f
        return p

    @classmethod
    def cleanup(cls):
        for p in cls._procs:
            try:
                p.terminate()
            except Exception:
                pass
        for p in cls._procs:
            try:
                p.wait(timeout=3)
            except Exception:
                try:
                    p.kill()
                except Exception:
                    pass
        cls._procs = []


def veth(a, b, ns_a=None, ns_b=None):
    """建 veth 对；端点可分别放进不同 netns（默认当前 netns）。"""
    run(["ip", "link", "add", a, "type", "veth", "peer", "name", b])
    if ns_a is not None:
        run(["ip", "link", "set", a, "netns", str(ns_a.p.pid)])
    if ns_b is not None:
        run(["ip", "link", "set", b, "netns", str(ns_b.p.pid)])


def veth_move(a, b, ns):
    """建 veth 并**立刻**把 b 端移进 ns，再返回（不 up、不配地址）。

    实测：接口已 UP 且已加地址后再 `ip link set ... netns`，在 userns 里会
    返回 rc=0 但接口实际没到位（b 端从两个 netns 里都消失）。先移动后配置是稳定的。
    """
    run(["ip", "link", "add", a, "type", "veth", "peer", "name", b])
    run(["ip", "link", "set", b, "netns", str(ns.p.pid)])
    if b not in ns.run(["ip", "link", "show"]).stdout:
        raise RuntimeError("veth %s 未进入 netns %s" % (b, ns.name))


def up(iface, ns=None, lo=False):
    target = [iface] + (["lo"] if lo else [])
    if ns is None:
        for i in target:
            run(["ip", "link", "set", i, "up"])
    else:
        for i in target:
            ns.run(["ip", "link", "set", i, "up"])


def addr(cidr, iface, ns=None):
    cmd = ["ip", "addr", "add", cidr, "dev", iface, "nodad"]
    (ns.run(cmd) if ns else run(cmd))


def mac(iface, value, ns=None):
    cmd = ["ip", "link", "set", "dev", iface, "address", value]
    (ns.run(cmd) if ns else run(cmd))


def route(dst, via, ns=None):
    cmd = ["ip", "-6", "route", "add", dst, "via", via]
    (ns.run(cmd) if ns else run(cmd))


def ifindex(iface, ns=None):
    """接口索引。

    不能用 /sys/class/net：sysfs 是全局的，不反映非 init netns 内新建的接口
    （实测：userns 内建的 cli0 在 /sys/class/net 下不存在）。
    """
    if ns is None:
        return socket.if_nametoindex(iface)
    r = ns.run([sys.executable, "-c",
                "import socket,sys;print(socket.if_nametoindex(sys.argv[1]))", iface])
    return int(r.stdout.strip())


def ll_addr(iface, ns=None):
    r = ns.run(["ip", "-6", "addr", "show", "dev", iface]) if ns else \
        run(["ip", "-6", "addr", "show", "dev", iface])
    m = re.search(r"inet6 (fe80::[0-9a-f:]+)/", r.stdout)
    return m.group(1) if m else None


# ------------------------------------------------------------------ dnsmasq 进程

class Daemon:
    def __init__(self, argv, logpath):
        self.logpath = logpath
        self.fh = open(logpath, "wb")
        self.p = subprocess.Popen(argv, stdout=self.fh, stderr=subprocess.STDOUT)
        self.argv = argv

    def alive(self):
        return self.p.poll() is None

    def stop(self, sig=15):
        if self.p.poll() is None:
            self.p.send_signal(sig)
        try:
            self.p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait(timeout=5)
        self.fh.close()

    def log(self):
        try:
            with open(self.logpath, "rb") as f:
                return f.read().decode("utf-8", "replace")
        except FileNotFoundError:
            return ""


def start_dnsmasq(bin_path, conf_text, workdir, logname, extra=(), wait_pattern=None,
                  timeout=20, ns=None):
    """写配置、起 `dnsmasq -d --log-facility=-`，日志由 shell 重定向（README §4.3）。

    `--log-facility=-` 让 dnsmasq 写 stderr；userns 内无法 chown 日志文件，
    所以不用 `--log-facility=<file>`。
    """
    conf = os.path.join(workdir, logname + ".conf")
    log = os.path.join(workdir, logname + ".log")
    with open(conf, "w") as f:
        f.write(conf_text)
    argv = [bin_path, "-d", "--log-facility=-", "--conf-file=" + conf] + list(extra)
    if ns is None:
        d = Daemon(argv, log)
    else:
        d = Daemon(["nsenter", "-t", str(ns.p.pid), "-n", "--"] + argv, log)
    if wait_pattern:
        if not wait_log(log, wait_pattern, timeout, proc=d.p):
            raise RuntimeError("dnsmasq 未在 %ds 内就绪（%s），日志：\n%s"
                               % (timeout, logname, d.log()[-4000:]))
    return d


def wait_log(logpath, pattern, timeout=20, proc=None):
    deadline = time.time() + timeout
    rx = re.compile(pattern)
    while time.time() < deadline:
        try:
            with open(logpath, "rb") as f:
                txt = f.read().decode("utf-8", "replace")
            if rx.search(txt):
                return True
        except FileNotFoundError:
            pass
        if proc is not None and proc.poll() is not None:
            return False
        time.sleep(0.05)
    return False


# ------------------------------------------------------------------ 结果记录

class Case:
    """机器可读结果行（一行一条，便于 grep / 汇总）。"""

    def __init__(self, suite, bin_path=None):
        self.suite = suite
        self.bin = binary_info(bin_path or BIN_DEFAULT)
        self.passed = self.failed = self.skipped = 0
        self.rows = []
        self.obs_store = {}

    def begin(self, case):
        print("CASE_BEGIN suite=%s case=%s sha256=%s" % (self.suite, case, self.bin["sha256"]),
              flush=True)

    def obs(self, case, **kv):
        body = " ".join("%s=%s" % (k, v) for k, v in kv.items())
        self.obs_store.setdefault(case, {}).update(kv)
        print("OBS case=%s %s" % (case, body), flush=True)

    def check(self, case, name, expect, actual):
        verdict = "PASS" if str(expect) == str(actual) else "FAIL"
        if verdict == "PASS":
            self.passed += 1
        else:
            self.failed += 1
        self.rows.append((case, name, str(expect), str(actual), verdict))
        print("CHECK case=%s name=%s expect=%s actual=%s verdict=%s"
              % (case, name, expect, actual, verdict), flush=True)

    def skip(self, case, name, why):
        self.skipped += 1
        self.rows.append((case, name, "-", "-", "SKIP"))
        print("CHECK case=%s name=%s verdict=SKIP why=%s" % (case, name, why), flush=True)

    def result(self, artifacts):
        verdict = "PASS" if self.failed == 0 else "FAIL"
        print("CASE_RESULT suite=%s verdict=%s passed=%d failed=%d skipped=%d sha256=%s artifacts=%s"
              % (self.suite, verdict, self.passed, self.failed, self.skipped,
                 self.bin["sha256"], artifacts), flush=True)
        return 0 if self.failed == 0 else 1


def artifacts_dir(label):
    root = os.environ.get("V6_ARTIFACTS", "/tmp/dnsmasq-v6-" + label)
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
    d = os.path.join(root, stamp)
    os.makedirs(d, exist_ok=True)
    return d


# ================================================================== DHCPv6

OPT = {
    "client-id": 1, "server-id": 2, "ia-na": 3, "ia-ta": 4, "iaaddr": 5,
    "oro": 6, "preference": 7, "elapsed": 8, "relay-msg": 9, "auth": 11,
    "unicast": 12, "status": 13, "rapid-commit": 14, "user-class": 15,
    "vendor-class": 16, "vendor-opts": 17, "interface-id": 18,
    "reconf-msg": 19, "reconf-accept": 20, "sip-domain": 21, "sip-addr": 22,
    "dns-servers": 23, "domain-search": 24, "ia-pd": 25, "iaprefix": 26,
    "nis-domain": 27, "nisp-domain": 28, "niss-domain": 29, "sntp": 31,
    "info-refresh": 32, "client-mac": 79, "client-linklayer": 79,
}
OPT_NAME = {v: k for k, v in OPT.items()}

DHCP6 = {
    1: "SOLICIT", 2: "ADVERTISE", 3: "REQUEST", 4: "CONFIRM", 5: "RENEW",
    6: "REBIND", 7: "REPLY", 8: "RELEASE", 9: "DECLINE", 10: "RECONFIGURE",
    11: "INFORMATION-REQUEST", 12: "RELAY-FORW", 13: "RELAY-REPL",
}
STATUS = {0: "Success", 1: "UnspecFail", 2: "NoAddrsAvail", 3: "NoBinding",
          4: "NotOnLink", 5: "UseMulticast"}


def opt6(code, data):
    return struct.pack("!HH", code, len(data)) + data


def parse6(buf, off=0):
    """解析 DHCPv6 选项序列，返回 [(code, value)]，越界即停。"""
    out = []
    i = off
    while i + 4 <= len(buf):
        code, ln = struct.unpack("!HH", buf[i:i + 4])
        val = buf[i + 4:i + 4 + ln]
        out.append((code, val))
        i += 4 + ln
    return out


def get_opt(opts, code, nth=0):
    seen = 0
    for c, v in opts:
        if c == code:
            if seen == nth:
                return v
            seen += 1
    return None


def dhcp6_msg(msg_type, xid, opts):
    return struct.pack("!B", msg_type) + struct.pack("!I", xid)[1:] + b"".join(
        opt6(c, v) for c, v in opts)


def relay_forw(hop, link_addr, peer_addr, inner, extra=()):
    import ipaddress

    hdr = struct.pack("!BB", 12, hop) + ipaddress.IPv6Address(link_addr).packed + \
        ipaddress.IPv6Address(peer_addr).packed
    opts = b"".join(opt6(c, v) for c, v in extra)
    return hdr + opt6(9, inner) + opts


def relay_repl(hop, link_addr, peer_addr, inner, extra=()):
    import ipaddress

    hdr = struct.pack("!BB", 13, hop) + ipaddress.IPv6Address(link_addr).packed + \
        ipaddress.IPv6Address(peer_addr).packed
    opts = b"".join(opt6(c, v) for c, v in extra)
    return hdr + opt6(9, inner) + opts


def duid_ll(mac_bytes):
    """DUID-LL（类型 3，hw type 1 ethernet）。"""
    return struct.pack("!HH", 3, 1) + mac_bytes


def duid_en(enterprise, body):
    return struct.pack("!HI", 2, enterprise) + body


def ia_na(iaid, t1=0, t2=0, subopts=()):
    return struct.pack("!III", iaid, t1, t2) + b"".join(opt6(c, v) for c, v in subopts)


def iaaddr(addr_str, preferred=0, valid=0):
    import ipaddress

    return ipaddress.IPv6Address(addr_str).packed + struct.pack("!II", preferred, valid)


def parse_ia(buf):
    """解析 IA_NA/IA_TA/IA_PD 主体：iaid/T1/T2 + 子选项。"""
    if len(buf) < 12:
        return None
    iaid, t1, t2 = struct.unpack("!III", buf[:12])
    return {"iaid": iaid, "t1": t1, "t2": t2, "sub": parse6(buf, 12), "raw": buf}


def status_of(subopts):
    st = get_opt(subopts, 13)
    if st is None or len(st) < 2:
        return None
    code = struct.unpack("!H", st[:2])[0]
    return code, st[2:].decode("latin1")


class V6Client:
    """DHCPv6 客户端：绑定 ::/546，加入 ff02::1:2，收发原始 DHCPv6 报文。"""

    def __init__(self, iface, duid, port=546, ns=None):
        self.iface = iface
        self.duid = duid
        self.ns = ns
        self.idx = ifindex(iface, ns)
        s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
        # 收组播 RA/应答：加入 ff02::1:2（All_DHCP_Relay_Agents_and_Servers）
        try:
            s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_JOIN_GROUP,
                         socket.inet_pton(socket.AF_INET6, "ff02::1:2") +
                         struct.pack("@I", self.idx))
        except OSError:
            pass
        s.bind(("::", port))
        s.settimeout(0.2)
        self.sock = s

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass

    def send(self, pkt, dst="ff02::1:2", port=547, scope=None):
        self.sock.sendto(pkt, (dst, port, 0, scope if scope is not None else self.idx))

    def recv_until(self, pred, timeout=6.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                data, src = self.sock.recvfrom(65535)
            except socket.timeout:
                continue
            if pred(data):
                return data, src
        return None, None

    def exchange(self, pkt, pred, timeout=6.0, dst="ff02::1:2", attempts=3):
        """发一条报文并等匹配的应答。

        重发是必要的：dnsmasq 用 bind-dynamic 时接口地址加入后 socket 才生效，
        第一条 SOLICIT 偶尔落在窗口里（实测首轮偶发丢包，重发后稳定）。
        """
        for i in range(attempts):
            self.send(pkt, dst)
            data, src = self.recv_until(pred, max(1.2, timeout / attempts))
            if data is not None:
                return data, src
        return None, None

    # -- 常用报文 ------------------------------------------------------
    def solicit(self, xid, iaid=1, oro=(23, 24), extra=(), want_addr=True):
        opts = [(1, self.duid)]
        if want_addr:
            opts.append((3, ia_na(iaid)))
        if oro:
            opts.append((6, b"".join(struct.pack("!H", c) for c in oro)))
        opts.append((8, b"\x00\x00"))
        opts.extend(extra)
        return dhcp6_msg(1, xid, opts)

    def request(self, xid, server_duid, iaid, addr, preferred=0, valid=0, extra=()):
        opts = [(1, self.duid), (2, server_duid),
                (3, ia_na(iaid, 0, 0, [(5, iaaddr(addr, preferred, valid))]))]
        opts.extend(extra)
        return dhcp6_msg(3, xid, opts)

    def renew(self, xid, server_duid, iaid, addr, extra=()):
        opts = [(1, self.duid), (2, server_duid),
                (3, ia_na(iaid, 0, 0, [(5, iaaddr(addr))]))]
        opts.extend(extra)
        return dhcp6_msg(5, xid, opts)

    def rebind(self, xid, iaid, addr, extra=()):
        opts = [(1, self.duid), (3, ia_na(iaid, 0, 0, [(5, iaaddr(addr))]))]
        opts.extend(extra)
        return dhcp6_msg(6, xid, opts)

    def release(self, xid, server_duid, iaid, addr):
        return dhcp6_msg(8, xid, [(1, self.duid), (2, server_duid),
                                  (3, ia_na(iaid, 0, 0, [(5, iaaddr(addr))]))])

    def decline(self, xid, server_duid, iaid, addr):
        return dhcp6_msg(9, xid, [(1, self.duid), (2, server_duid),
                                  (3, ia_na(iaid, 0, 0, [(5, iaaddr(addr))]))])

    def confirm(self, xid, iaid, addrs):
        return dhcp6_msg(4, xid, [(1, self.duid),
                                  (3, ia_na(iaid, 0, 0, [(5, iaaddr(a)) for a in addrs]))])


CLIENT_RUNNER = r"""
import json, socket, struct, sys, time

spec = json.load(open(sys.argv[1]))
s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
idx = socket.if_nametoindex(spec["iface"])
try:
    s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_JOIN_GROUP,
                 socket.inet_pton(socket.AF_INET6, "ff02::1:2") + struct.pack("@I", idx))
except OSError:
    pass
s.bind(("::", spec.get("sport", 546)))
s.settimeout(0.2)
out = []
for step in spec["packets"]:
    pkt = bytes.fromhex(step["hex"])
    want = step.get("want")  # 期望的首字节列表，None=任意
    dst = step.get("dst", "ff02::1:2")
    dport = step.get("dport", 547)
    got = None
    deadline = time.time() + step.get("timeout", 8)
    tries = 0
    while time.time() < deadline and got is None:
        if tries < step.get("attempts", 3) and (
                tries == 0 or time.time() > deadline - step.get("timeout", 8) / 3 * (3 - tries)):
            s.sendto(pkt, (dst, dport, 0, idx))
            tries += 1
        try:
            data, src = s.recvfrom(65535)
        except socket.timeout:
            continue
        if want is None or (data and data[0] in want):
            got = {"hex": data.hex(), "src": src[0]}
    out.append(got)
print(json.dumps(out))
"""


def ns_probe(ns, iface, packets, sport=546):
    """在指定 netns 内收发 DHCPv6。

    必须用子进程：socket 属于创建它的 netns，AF_INET6 套接字不能跨 netns 移动。
    packets 是 [{hex, want?, dst?, dport?, timeout?, attempts?}]，返回同长度的
    [{hex, src} | None]。
    """
    spec = {"iface": iface, "sport": sport, "packets": packets}
    fd, path = tempfile.mkstemp(suffix=".json", prefix="v6probe-")
    try:
        with os.fdopen(fd, "w") as f:
            json.dump(spec, f)
        r = ns.run([sys.executable, "-c", CLIENT_RUNNER, path])
    finally:
        try:
            os.unlink(path)
        except OSError:
            pass
    return json.loads(r.stdout.strip() or "[]")


def summarize_reply(pkt):
    """把一条 DHCPv6 报文压成便于断言/落盘的结构。"""
    t = pkt[0]
    xid = struct.unpack("!I", b"\x00" + pkt[1:4])[0]
    opts = parse6(pkt, 4)
    rec = {"type": t, "type_name": DHCP6.get(t, "?"), "xid": xid, "opts": {}}
    for c, v in opts:
        rec["opts"].setdefault(c, []).append(v)
    rec["server_id"] = get_opt(opts, 2)
    rec["client_id"] = get_opt(opts, 1)
    rec["preference"] = get_opt(opts, 7)
    st = get_opt(opts, 13)
    if st and len(st) >= 2:
        rec["top_status"] = (struct.unpack("!H", st[:2])[0], st[2:].decode("latin1"))
    ia = get_opt(opts, 3)
    if ia is not None:
        p = parse_ia(ia)
        rec["ia_na"] = p
        rec["ia_status"] = status_of(p["sub"])
        iaaddrs = []
        for c, v in p["sub"]:
            if c == 5 and len(v) >= 24:
                import ipaddress

                iaaddrs.append({
                    "addr": str(ipaddress.IPv6Address(v[:16])),
                    "preferred": struct.unpack("!I", v[16:20])[0],
                    "valid": struct.unpack("!I", v[20:24])[0],
                })
        rec["ia_addrs"] = iaaddrs
        rec["ia_sub_status"] = status_of(p["sub"])
    return rec


def hexdump_short(b, limit=64):
    return b[:limit].hex(" ") + ("…" if len(b) > limit else "")


# ================================================================== ICMPv6 / RA

ND_ROUTER_SOLICIT = 133
ND_ROUTER_ADVERT = 134
RA_OPT = {1: "source-link-layer", 2: "target-link-layer", 3: "prefix-info",
          4: "redirected-header", 5: "mtu", 24: "route-info", 25: "rdnss",
          31: "dnssl", 19: "unknown"}
RA_FLAG_M = 0x80
RA_FLAG_O = 0x40


def icmp6_checksum(src, dst, payload):
    pseudo = src + dst + struct.pack("!I", len(payload)) + b"\x00\x00\x00" + \
        struct.pack("!B", 58)
    data = pseudo + payload
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return (~total) & 0xFFFF


class RAListener:
    """在指定接口上收 RA（ICMPv6 type 134）。

    原始 ICMPv6 套接字在 userns 内可用（README §4.1：需 CAP_NET_RAW，userns 提供）。
    接收侧仍需加入 ff02::1 组播组，否则收不到目的为 all-nodes 的 RA。
    """

    def __init__(self, iface, ns=None):
        self.iface = iface
        self.ns = ns
        self.idx = ifindex(iface, ns)
        s = socket.socket(socket.AF_INET6, socket.SOCK_RAW, socket.IPPROTO_ICMPV6)
        s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_JOIN_GROUP,
                     socket.inet_pton(socket.AF_INET6, "ff02::1") + struct.pack("@I", self.idx))
        s.settimeout(0.2)
        self.sock = s

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass

    def send_rs(self, src_ll=None, dst="ff02::2"):
        """发 Router Solicitation，触发 dnsmasq 立即回 RA。

        校验和必须自己算：raw ICMPv6 套接字在本内核上不会自动补 checksum
        （实测：不算时 dnsmasq 忽略该 RS）。
        """
        opts = b""
        if src_ll:
            opts = struct.pack("!BB", 1, 1) + bytes.fromhex(src_ll.replace(":", ""))
        body = struct.pack("!BBHI", ND_ROUTER_SOLICIT, 0, 0, 0) + opts
        src = socket.inet_pton(socket.AF_INET6, "::")
        ck = icmp6_checksum(src, socket.inet_pton(socket.AF_INET6, dst), body)
        body = body[:2] + struct.pack("!H", ck) + body[4:]
        self.sock.sendto(body, (dst, 0, 0, self.idx))

    def recv_ra(self, timeout=8.0, count=1):
        out = []
        deadline = time.time() + timeout
        while time.time() < deadline and len(out) < count:
            try:
                data, src = self.sock.recvfrom(4096)
            except socket.timeout:
                continue
            if data and data[0] == ND_ROUTER_ADVERT:
                out.append(parse_ra(data, src))
        return out


def parse_ra(pkt, src=None):
    cur_hop, flags, lifetime = struct.unpack("!BBH", pkt[4:8])
    rec = {
        "type": pkt[0], "cur_hop_limit": cur_hop, "flags": flags,
        "M": bool(flags & RA_FLAG_M), "O": bool(flags & RA_FLAG_O),
        "router_lifetime": lifetime,
        "reachable_time": struct.unpack("!I", pkt[8:12])[0],
        "retrans_timer": struct.unpack("!I", pkt[12:16])[0],
        "src": src[0] if src else None, "prefixes": [], "rdnss": [],
        "dnssl": [], "mtu": None, "raw_len": len(pkt), "options": [],
    }
    i = 16
    while i + 2 <= len(pkt):
        t, ln = pkt[i], pkt[i + 1]
        body = pkt[i + 2:i + 2 + ln * 8 - 2]
        rec["options"].append((t, body))
        if t == 3 and len(body) >= 30:
            pref_len = body[0]
            pflags = body[1]
            valid = struct.unpack("!I", body[2:6])[0]
            preferred = struct.unpack("!I", body[6:10])[0]
            import ipaddress

            rec["prefixes"].append({
                "prefix": "%s/%d" % (ipaddress.IPv6Address(body[14:30]), pref_len),
                "on_link": bool(pflags & 0x80), "autonomous": bool(pflags & 0x40),
                "valid": valid, "preferred": preferred,
            })
        elif t == 5 and len(body) >= 6:
            rec["mtu"] = struct.unpack("!I", body[2:6])[0]
        elif t == 25 and len(body) >= 22:
            # RDNSS：type(1) len(1) reserved(2) lifetime(4) addr...；body 已去掉
            # type+len，所以 lifetime 在 body[2:6]（踩过：读 body[0:4] 会得到
            # reserved<<16 | lifetime>>16，把 0xffffffff 读成 65535）。
            lt = struct.unpack("!I", body[2:6])[0]
            import ipaddress

            addrs = []
            for j in range(6, len(body), 16):
                if j + 16 <= len(body):
                    addrs.append(str(ipaddress.IPv6Address(body[j:j + 16])))
            rec["rdnss"].append({"lifetime": lt, "addrs": addrs})
        elif t == 31 and len(body) >= 8:
            lt = struct.unpack("!I", body[2:6])[0]
            rec["dnssl"].append({"lifetime": lt, "raw": body[6:].hex(" ")})
        i += ln * 8
    return rec


# ================================================================== DNS 线格式

QT = {"A": 1, "NS": 2, "CNAME": 5, "SOA": 6, "PTR": 12, "MX": 15, "TXT": 16,
      "AAAA": 28, "SRV": 33, "AXFR": 252, "OPT": 41, "ANY": 255}
QT_NAME = {v: k for k, v in QT.items()}
RC = {0: "NOERROR", 1: "FORMERR", 2: "SERVFAIL", 3: "NXDOMAIN", 4: "NOTIMP",
      5: "REFUSED"}
CL_EDE = 15


def dns_name(name):
    """把名字编码为 wire 格式；保留原始大小写（0x20 用例需要）。"""
    out = b""
    if name in (".", ""):
        return b"\x00"
    for label in name.rstrip(".").split("."):
        b = label.encode("latin1")
        out += bytes([len(b)]) + b
    return out + b"\x00"


def dns_read_name(buf, off):
    labels = []
    jumped = False
    orig = off
    while True:
        if off >= len(buf):
            break
        ln = buf[off]
        if ln == 0:
            off += 1
            break
        if ln & 0xC0:
            ptr = struct.unpack("!H", buf[off:off + 2])[0] & 0x3FFF
            if not jumped:
                orig = off + 2
            jumped = True
            off = ptr
            continue
        labels.append(buf[off + 1:off + 1 + ln].decode("latin1"))
        off += 1 + ln
    return ".".join(labels), (orig if jumped else off)


def opt_rr(udp_size=1232, do=False, options=(), rdlen_override=None):
    """OPT RR。options 是 [(code, data)]，例如 ECS(8) / EDE(15) / MAC(65001)。"""
    rdata = b"".join(struct.pack("!HH", c, len(d)) + d for c, d in options)
    ttl = (1 << 16) if do else 0
    rdlen = len(rdata) if rdlen_override is None else rdlen_override
    return b"\x00" + struct.pack("!HHIH", 41, udp_size, ttl, rdlen) + rdata


def build_query(name, qtype="A", qid=0x1234, rd=True, edns=None, cd=False,
                do=False, opcode=0):
    flags = 0x0100 if rd else 0
    if cd:
        flags |= 0x0010
    hdr = struct.pack("!HHHHHH", qid, flags, 1, 0, 0, 1 if edns is not None else 0)
    q = dns_name(name) + struct.pack("!HH", QT[qtype.upper()] if isinstance(qtype, str) else qtype, 1)
    body = hdr + q
    if edns is not None:
        body += opt_rr(**(edns if isinstance(edns, dict) else {}))
    return body


def parse_dns(buf):
    if len(buf) < 12:
        return None
    qid, flags, qd, an, ns, ar = struct.unpack("!HHHHHH", buf[:12])
    rec = {
        "id": qid, "flags": flags, "qr": bool(flags & 0x8000),
        "opcode": (flags >> 11) & 0xF, "aa": bool(flags & 0x0400),
        "tc": bool(flags & 0x0200), "rd": bool(flags & 0x0100),
        "ra": bool(flags & 0x0080), "ad": bool(flags & 0x0020),
        "cd": bool(flags & 0x0010),
        "rcode": flags & 0xF, "rcode_name": RC.get(flags & 0xF, str(flags & 0xF)),
        "qdcount": qd, "ancount": an, "nscount": ns, "arcount": ar,
        "questions": [], "answer": [], "authority": [], "additional": [],
        "opt": None, "ede": [], "wire": buf,
    }
    off = 12
    for _ in range(qd):
        name, off = dns_read_name(buf, off)
        if off + 4 > len(buf):
            break
        qt, qc = struct.unpack("!HH", buf[off:off + 4])
        off += 4
        rec["questions"].append({"name": name, "qtype": qt, "qtype_name": QT_NAME.get(qt, str(qt))})
    for section, cnt in (("answer", an), ("authority", ns), ("additional", ar)):
        for _ in range(cnt):
            name, off = dns_read_name(buf, off)
            if off + 10 > len(buf):
                break
            rtype, rclass, ttl, rdlen = struct.unpack("!HHIH", buf[off:off + 10])
            off += 10
            rdata = buf[off:off + rdlen]
            off += rdlen
            rr = {"name": name, "type": rtype, "type_name": QT_NAME.get(rtype, str(rtype)),
                  "class": rclass, "ttl": ttl, "rdlen": rdlen, "rdata": rdata}
            if rtype == 1 and rdlen == 4:
                rr["value"] = socket.inet_ntoa(rdata)
            elif rtype == 28 and rdlen == 16:
                rr["value"] = socket.inet_ntop(socket.AF_INET6, rdata)
            elif rtype == 6:
                mname, o2 = dns_read_name(buf, off - rdlen)
                rname, o2 = dns_read_name(buf, o2)
                serial, refresh, retry, expire, minimum = struct.unpack("!IIIII", buf[o2:o2 + 20])
                rr["value"] = {"mname": mname, "rname": rname, "serial": serial,
                               "refresh": refresh, "retry": retry,
                               "expire": expire, "minimum": minimum}
            elif rtype == 16:
                txt = []
                i = 0
                while i < len(rdata):
                    ln = rdata[i]
                    txt.append(rdata[i + 1:i + 1 + ln].decode("latin1"))
                    i += 1 + ln
                rr["value"] = txt
            elif rtype == 41:
                rec["opt"] = {"udp_size": rclass, "ttl": ttl, "rdata": rdata}
                i = 0
                while i + 4 <= len(rdata):
                    code, ln = struct.unpack("!HH", rdata[i:i + 4])
                    val = rdata[i + 4:i + 4 + ln]
                    i += 4 + ln
                    if code == CL_EDE:
                        ede_code = struct.unpack("!H", val[:2])[0] if len(val) >= 2 else None
                        rec["ede"].append({"code": ede_code,
                                           "text": val[2:].decode("latin1")})
                    elif code == 8:
                        rec.setdefault("ecs", val.hex(" "))
                    elif code == 65001:
                        rec.setdefault("mac_opt", val.hex(" "))
            rec[section].append(rr)
    return rec


def ttl_of(rec, rtype="A"):
    for rr in rec["answer"]:
        if rr["type_name"] == rtype:
            return rr["ttl"]
    return None


def answer_addrs(rec):
    return [rr["value"] for rr in rec["answer"] if rr["type_name"] in ("A", "AAAA")]


# ------------------------------------------------------------------ DNS 传输

def udp_query(server, port, payload, timeout=4.0, source=None):
    s = socket.socket(socket.AF_INET6 if ":" in server else socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(timeout)
    if source:
        s.bind((source, 0))
    try:
        s.sendto(payload, (server, port))
        data, _ = s.recvfrom(65535)
        return data
    except socket.timeout:
        return None
    finally:
        s.close()


def tcp_query(server, port, payload, timeout=4.0, source=None, keep_open=False,
              split_write=False):
    """DNS over TCP，2 字节长度前缀。返回 (response_bytes|None, sock|None)。"""
    fam = socket.AF_INET6 if ":" in server else socket.AF_INET
    s = socket.socket(fam, socket.SOCK_STREAM)
    s.settimeout(timeout)
    if source:
        s.bind((source, 0))
    try:
        s.connect((server, port))
    except OSError as exc:
        s.close()
        return None, None, str(exc)
    frame = struct.pack("!H", len(payload)) + payload
    if split_write:
        s.sendall(frame[:1])
        time.sleep(0.05)
        s.sendall(frame[1:4])
        time.sleep(0.05)
        s.sendall(frame[4:])
    else:
        s.sendall(frame)
    try:
        head = recv_exact(s, 2)
        if head is None:
            s.close()
            return None, None, "eof-on-length"
        (ln,) = struct.unpack("!H", head)
        body = recv_exact(s, ln)
        if keep_open:
            return body, s, None
        s.close()
        return body, None, None
    except socket.timeout:
        if keep_open:
            return None, s, "timeout"
        s.close()
        return None, None, "timeout"


def recv_exact(s, n):
    buf = b""
    while len(buf) < n:
        try:
            chunk = s.recv(n - len(buf))
        except socket.timeout:
            raise
        if not chunk:
            return None
        buf += chunk
    return buf


class Upstream:
    """可插桩的上游 DNS fixture：记录收到的原始字节，按 handler 回包或不回包。"""

    def __init__(self, port=15353, host="127.0.0.1", handler=None, tcp=True):
        self.port = port
        self.handler = handler or default_upstream_handler
        self.queries = []       # [(transport, raw_bytes, parsed)]
        self.host = host
        self._stop = False
        self.usock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.usock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.usock.bind((host, port))
        self.usock.settimeout(0.2)
        self.tsock = None
        if tcp:
            self.tsock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            self.tsock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            self.tsock.bind((host, port))
            self.tsock.listen(8)
            self.tsock.settimeout(0.2)
        self.threads = []
        self._start()

    def _start(self):
        import threading

        t = threading.Thread(target=self._udp_loop, daemon=True)
        t.start()
        self.threads.append(t)
        if self.tsock is not None:
            t2 = threading.Thread(target=self._tcp_loop, daemon=True)
            t2.start()
            self.threads.append(t2)

    def _udp_loop(self):
        while not self._stop:
            try:
                data, peer = self.usock.recvfrom(65535)
            except socket.timeout:
                continue
            except OSError:
                return
            parsed = parse_dns(data)
            self.queries.append(("udp", data, parsed))
            reply = self.handler(data, parsed, "udp")
            if reply is not None:
                try:
                    self.usock.sendto(reply, peer)
                except OSError:
                    pass

    def _tcp_loop(self):
        while not self._stop:
            try:
                conn, peer = self.tsock.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            try:
                conn.settimeout(5)
                head = recv_exact(conn, 2)
                if head is None:
                    conn.close()
                    continue
                (ln,) = struct.unpack("!H", head)
                body = recv_exact(conn, ln) or b""
                parsed = parse_dns(body)
                self.queries.append(("tcp", body, parsed))
                reply = self.handler(body, parsed, "tcp")
                if reply is not None:
                    conn.sendall(struct.pack("!H", len(reply)) + reply)
            except (socket.timeout, OSError):
                pass
            finally:
                try:
                    conn.close()
                except Exception:
                    pass

    def stop(self):
        self._stop = True
        for s in (self.usock, self.tsock):
            try:
                if s is not None:
                    s.close()
            except Exception:
                pass
        for t in self.threads:
            t.join(timeout=2)

    def names_seen(self):
        return [q["questions"][0]["name"] for _, _, q in self.queries if q and q["questions"]]

    def raw_of(self, idx=-1):
        return self.queries[idx][1]


def nxdomain_reply(parsed, soa=True, ttl=300, minimum=60, zone="example"):
    """NXDOMAIN 回包；soa=None 时**不带** SOA（用于 neg-ttl 的对照）。"""
    auth = [soa_rr(zone=zone, ttl=ttl, minimum=minimum)] if soa else []
    return dns_make_reply(parsed, [], authority=auth, rcode=3)


def servfail_reply(parsed):
    return dns_make_reply(parsed, [], rcode=2)


def default_upstream_handler(data, parsed, transport):
    """默认上游：A→192.0.2.10 TTL=300；AAAA→2001:db8::10；其他 NODATA+SOA。"""
    if not parsed or not parsed["questions"]:
        return None
    q = parsed["questions"][0]
    name = q["name"]
    qtype = q["qtype"]
    answers = []
    if qtype == 1:
        answers = [dns_name(name) + struct.pack("!HHIH", 1, 1, 300, 4) +
                   socket.inet_aton("192.0.2.10")]
    elif qtype == 28:
        answers = [dns_name(name) + struct.pack("!HHIH", 28, 1, 300, 16) +
                   socket.inet_pton(socket.AF_INET6, "2001:db8::10")]
    soa = dns_name("ns.example") + dns_name("hostmaster.example") + \
        struct.pack("!IIIII", 1, 3600, 600, 86400, 60)
    authority = [dns_name("example") + struct.pack("!HHIH", 6, 1, 300, len(soa)) + soa]
    return dns_make_reply(parsed, answers, authority=authority, rcode=0)


def dns_make_reply(query, answers, authority=(), additional=(), rcode=0,
                   flags_extra=0x8000 | 0x0080, qname_override=None,
                   echo_question=True, echo_opt=True):
    """按给定 section 造回包。question 默认回显（0x20 用例需要按收到的原样回显）。"""
    q = query["questions"][0] if query and query["questions"] else {"name": "x", "qtype": 1}
    name = qname_override if qname_override is not None else q["name"]
    qsec = dns_name(name) + struct.pack("!HH", q["qtype"], 1) if echo_question else b""
    opt = b""
    if echo_opt and query and query.get("opt") is not None:
        # 上游应答必须自带 OPT，否则 dnsmasq 认为客户端没要 EDNS 而剥掉伪头，
        # 于是 EDE 也不会附加（实测：不带 OPT 时 rebind 拒绝看不到 EDE 15）。
        opt = opt_rr(udp_size=1232, do=False)
    hdr = struct.pack("!HHHHHH", query["id"] if query else 0,
                      flags_extra | (rcode & 0xF),
                      1 if echo_question else 0, len(answers), len(authority),
                      len(additional) + (1 if opt else 0))
    return hdr + qsec + b"".join(answers) + b"".join(authority) + \
        b"".join(additional) + opt


def soa_rr(zone="example", ttl=300, minimum=60, serial=1):
    soa = dns_name("ns.%s" % zone) + dns_name("hostmaster.%s" % zone) + \
        struct.pack("!IIIII", serial, 3600, 600, 86400, minimum)
    return dns_name(zone) + struct.pack("!HHIH", 6, 1, ttl, len(soa)) + soa


def a_rr(name, ip, ttl=300):
    return dns_name(name) + struct.pack("!HHIH", 1, 1, ttl, 4) + socket.inet_aton(ip)


class DnsClient:
    """面向 dnsmasq 监听面的最小客户端（UDP/TCP）。"""

    def __init__(self, server, port, source=None):
        self.server = server
        self.port = port
        self.source = source

    def q(self, name, qtype="A", qid=None, edns=None, timeout=4.0, do=False):
        qid = qid if qid is not None else (int.from_bytes(os.urandom(2), "big"))
        pkt = build_query(name, qtype, qid=qid, edns=edns, do=do)
        raw = udp_query(self.server, self.port, pkt, timeout=timeout, source=self.source)
        return None if raw is None else parse_dns(raw)

    def qtcp(self, name, qtype="A", qid=None, edns=None, timeout=4.0):
        qid = qid if qid is not None else (int.from_bytes(os.urandom(2), "big"))
        pkt = build_query(name, qtype, qid=qid, edns=edns)
        raw, _, err = tcp_query(self.server, self.port, pkt, timeout=timeout, source=self.source)
        return (None, err) if raw is None else (parse_dns(raw), None)


# ------------------------------------------------------------------ 杂项

def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def wait_until(pred, timeout=8.0, interval=0.05):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if pred():
            return True
        time.sleep(interval)
    return False


def parse_leases6(path):
    """读 dnsmasq 租约文件里的 DHCPv6 行。

    格式：`<expiry> <iaid> <addr> <hostname> <clid>`；DUID 行以 `duid ` 开头。
    """
    out = {"duid": None, "leases": []}
    try:
        with open(path) as f:
            for line in f:
                parts = line.split()
                if not parts:
                    continue
                if parts[0] == "duid":
                    out["duid"] = parts[1]
                elif len(parts) >= 3 and ":" in parts[2]:
                    out["leases"].append({"expiry": int(parts[0]), "iaid": parts[1],
                                          "addr": parts[2],
                                          "hostname": parts[3] if len(parts) > 3 else "",
                                          "clid": parts[4] if len(parts) > 4 else ""})
    except FileNotFoundError:
        pass
    return out


def jline(**kv):
    print("OBS " + " ".join("%s=%s" % (k, v) for k, v in kv.items()), flush=True)
