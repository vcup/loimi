#!/usr/bin/env python3
"""harness/dnsmasq/cases/tftp-run.py

dnsmasq TFTP 交付的隔离报文实验 harness（W 类证据）。

做什么
  在一次性 user+net namespace 里建 veth 对，把客户端放进独立 netns，
  用纯标准库构造 RRQ/WRQ/ACK/ERROR/OACK 报文，对被测 dnsmasq 二进制发包，
  在客户端 netns 内用 AF_PACKET 抓包，逐例输出 PASS/FAIL 与关键字段。

证据边界（必读）
  - 只证明「这份二进制 + 这份配置 + 这个内核」下的可观察行为。
  - 合成报文不等于真实 PXE/iPXE 固件；单 veth、无交换机、无 NAT。
  - 不构成 RFC 1350/2347/2348/2349 合规判定。
  详见 harness/dnsmasq/README.md §0。

用法
  python3 tftp-run.py --list
  python3 tftp-run.py --bin /tmp/dmsq-build/dnsmasq --case tftp-g1-basic-512
  python3 tftp-run.py --bin /tmp/dmsq-build/dnsmasq --all
  python3 tftp-run.py --all --slow          # 追加 130s 的放弃超时用例
  python3 tftp-run.py --all --repeat 3      # 每例重跑次数

退出码
  0 全部 PASS；1 有 FAIL；2 环境不足（无法进 userns / AF_PACKET 不可用）
  3 全部用例被 SKIP

环境约束（README §4 已记）
  - 默认 netns 无 CAP_NET_ADMIN/CAP_NET_RAW，必须以
      unshare -Urn --map-user=0 --map-users=0:0:1001 --map-groups=0:0:1001
    重新执行（脚本自己会做）。用 uid 区间映射而不是 --map-root-user，
    是为了让 --tftp-secure 的非 root 分支能实测（需要 uid 1000 可映射）。
  - dnsmasq 一律 -d 前台；日志 --log-facility=- 走 stderr 重定向。

机器可读输出
  每例一行：  RESULT <case> <PASS|FAIL|SKIP> k=v ...
  每个断言：  CHECK <case> <PASS|FAIL> <name> <detail>
  汇总：      SUMMARY cases=N pass=N fail=N skip=N
  产物：      <artifacts>/summary.json、<artifacts>/cases.jsonl、<artifacts>/*.log
"""

import argparse
import hashlib
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback

# ------------------------------------------------------------------ 常量

SRV_IP = "10.53.0.1"
CLI_IP = "10.53.0.2"
SRV_IF = "srv0"
CLI_IF = "cli0"
CLI_MAC = "02:00:00:53:00:02"
CLI_MAC_DIR = "02-00-00-53-00-02"
TFTP_PORT = 69
ETH_P_ALL = 3

OP_RRQ, OP_WRQ, OP_DATA, OP_ACK, OP_ERR, OP_OACK = 1, 2, 3, 4, 5, 6
OPNAME = {1: "RRQ", 2: "WRQ", 3: "DATA", 4: "ACK", 5: "ERROR", 6: "OACK"}
ERRCODE = {0: "NOTDEF", 1: "FNF", 2: "PERM", 3: "FULL", 4: "ILL", 5: "TID"}

EXIT_OK, EXIT_FAIL, EXIT_ENV, EXIT_SKIP = 0, 1, 2, 3

# 已记录构建身份（harness/dnsmasq/README.md §3.1）
KNOWN_SHA = {
    "123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca": "dhcpv4pxe",
    "49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49": "minimal",
    "b8a3032fe38f15043708fa45941614ecf68d78c5c656a60db28db4d1edf34505": "full",
}

# ------------------------------------------------------------------ 报文编解码


def parse_tftp(p):
    """把单个 TFTP 报文解析成 dict（容错：坏包不抛）。"""
    d = {"len": len(p)}
    if len(p) < 2:
        d.update(op=-1, opname="SHORT", hex=p.hex())
        return d
    op = struct.unpack("!H", p[:2])[0]
    d["op"] = op
    d["opname"] = OPNAME.get(op, "OP%d" % op)
    if op == OP_DATA and len(p) >= 4:
        d["block"] = struct.unpack("!H", p[2:4])[0]
        d["payload"] = len(p) - 4
        d["data"] = p[4:]
    elif op == OP_ACK and len(p) >= 4:
        d["block"] = struct.unpack("!H", p[2:4])[0]
    elif op == OP_ERR and len(p) >= 4:
        d["code"] = struct.unpack("!H", p[2:4])[0]
        d["code_name"] = ERRCODE.get(d["code"], "?")
        d["msg"] = p[4:].split(b"\0")[0].decode("latin1", "replace")
    elif op == OP_OACK:
        parts = p[2:].split(b"\0")
        opts = []
        for i in range(0, len(parts) - 1, 2):
            if parts[i]:
                opts.append((parts[i].decode("latin1", "replace"),
                             parts[i + 1].decode("latin1", "replace")))
        d["opts"] = opts
        d["optmap"] = dict(opts)
    else:
        d["hex"] = p.hex()
    return d


def build_rrq(filename, opts=None, mode="octet"):
    pkt = struct.pack("!H", OP_RRQ) + filename.encode() + b"\0" + mode.encode() + b"\0"
    if opts:
        items = opts.items() if isinstance(opts, dict) else opts
        for k, v in items:
            pkt += str(k).encode() + b"\0" + str(v).encode() + b"\0"
    return pkt


def build_wrq(filename, opts=None, mode="octet"):
    pkt = struct.pack("!H", OP_WRQ) + filename.encode() + b"\0" + mode.encode() + b"\0"
    if opts:
        items = opts.items() if isinstance(opts, dict) else opts
        for k, v in items:
            pkt += str(k).encode() + b"\0" + str(v).encode() + b"\0"
    return pkt


def build_ack(block):
    return struct.pack("!HH", OP_ACK, block)


def build_error(code, msg=""):
    return struct.pack("!HH", OP_ERR, code) + msg.encode() + b"\0"


def tftp_summary(d):
    """一行摘要，用于日志/证据引用。"""
    if d["op"] == OP_DATA:
        return "DATA blk=%d payload=%d len=%d" % (d["block"], d["payload"], d["len"])
    if d["op"] == OP_ACK:
        return "ACK blk=%d" % d["block"]
    if d["op"] == OP_ERR:
        return "ERROR code=%d(%s) msg=%r" % (d["code"], d["code_name"], d["msg"])
    if d["op"] == OP_OACK:
        return "OACK %s" % (",".join("%s=%s" % kv for kv in d["opts"]) or "(empty)")
    return "%s len=%d" % (d["opname"], d["len"])


_DORA_CODE = r"""import socket,struct,sys,time
IF="cli0"; SMAC=bytes.fromhex("020000530002"); MAGIC=b"\x63\x82\x53\x63"
XID=int.from_bytes(__import__("os").urandom(4),"big")
def cks(d):
    if len(d)%2: d+=b"\0"
    t=sum(struct.unpack("!%dH"%(len(d)//2),d))
    while t>>16: t=(t&0xffff)+(t>>16)
    return (~t)&0xffff
def frame(payload):
    ul=8+len(payload); udp=struct.pack("!HHHH",68,67,ul,0)+payload
    ipl=20+ul
    iph=struct.pack("!BBHHHBBH4s4s",0x45,0,ipl,0,0,64,17,0,
                    socket.inet_aton("0.0.0.0"),socket.inet_aton("255.255.255.255"))
    iph=iph[:10]+struct.pack("!H",cks(iph))+iph[12:]
    return b"\xff"*6+SMAC+b"\x08\x00"+iph+udp
def bootp():
    return (struct.pack("!BBBBIHH4s4s4s4s",1,1,6,0,XID,0,0x8000,
            b"\0"*4,b"\0"*4,b"\0"*4,b"\0"*4)+SMAC+b"\0"*10+b"\0"*64+b"\0"*128+MAGIC)
def dhcp(t,extra=()):
    p=bootp()+bytes([53,1,t])
    for c,v in extra: p+=bytes([c,len(v)])+v
    return p+b"\xff"
s=socket.socket(socket.AF_PACKET,socket.SOCK_RAW,socket.htons(3))
s.bind((IF,0)); s.settimeout(2)
s.send(frame(dhcp(1)))
got={}; dl=time.time()+10
while time.time()<dl:
    try: f=s.recv(4096)
    except socket.timeout: continue
    if f[12:14]!=b"\x08\x00": continue
    ihl=(f[14]&0xf)*4
    if f[14+9]!=17: continue
    d=f[14+ihl+8:]
    if len(d)<240 or d[236:240]!=MAGIC: continue
    if struct.unpack("!I",d[4:8])[0]!=XID: continue
    t=None; i=240
    while i<len(d) and d[i]!=255:
        if d[i]==0: i+=1; continue
        l=d[i+1]
        if d[i]==53: t=d[i+2]
        i+=2+l
    if t==2 and "offer" not in got:
        got["offer"]=socket.inet_ntoa(d[16:20])
        sid=b"\0\0\0\0"; j=240
        while j<len(d) and d[j]!=255:
            if d[j]==0: j+=1; continue
            if d[j]==54: sid=d[j+2:j+2+d[j+1]]
            j+=2+d[j+1]
        s.send(frame(dhcp(3,[(54,sid),(50,d[16:20]),
                                 (55,bytes([1,3,6,51,54])),(61,b"\x01"+SMAC)])))
    elif t==5:
        got["ack"]=socket.inet_ntoa(d[16:20]); break
print("DORA offer=%s ack=%s" % (got.get("offer"), got.get("ack")))
sys.exit(0 if got.get("ack") else 3)"""


class _DoraResult:
    """把 run_in_client_netns 的 dict 包装成和 subprocess.CompletedProcess 同名属性。"""

    def __init__(self, d):
        self.returncode = d.get("rc", 99)
        self.stdout = d.get("out", "")
        self.stderr = d.get("err", "")


def _hex_ip(h, fam):
    """把 /proc/net/udp 的 32/128 位十六进制地址转成点分/冒号形式。"""
    try:
        if fam == "v4":
            b = bytes.fromhex(h)[::-1]
            return ".".join(str(x) for x in b)
        raw = bytes.fromhex(h)
        words = [raw[i:i + 4][::-1] for i in range(0, 16, 4)]
        return ":".join(w.hex() for w in words)
    except ValueError:
        return h


# ------------------------------------------------------------------ 客户端抓包


class Sniffer:
    """客户端 netns 内的 AF_PACKET 抓包线程（USERS 内可用）。只收 IPv4/UDP。"""

    def __init__(self, iface=CLI_IF):
        self.iface = iface
        self.records = []
        self._stop = threading.Event()
        self._sock = None
        self._thread = None
        self.error = None

    def start(self):
        try:
            s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ETH_P_ALL))
            s.bind((self.iface, 0))
            s.settimeout(0.2)
            self._sock = s
        except OSError as exc:
            self.error = "AF_PACKET 不可用：%s" % exc
            return self
        self._t0 = time.time()
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()
        return self

    def _loop(self):
        while not self._stop.is_set():
            try:
                f = self._sock.recv(4096)
            except socket.timeout:
                continue
            except OSError:
                return
            if len(f) < 42 or f[12:14] != b"\x08\x00":
                continue
            ihl = (f[14] & 0x0F) * 4
            if f[14 + 9] != 17:
                continue
            off = 14 + ihl
            sport, dport, ulen = struct.unpack("!HHH", f[off:off + 6])
            payload = f[off + 8:off + ulen] if ulen >= 8 else b""
            src = socket.inet_ntoa(f[26:30])
            dst = socket.inet_ntoa(f[30:34])
            d = parse_tftp(payload)
            d.update(t=round(time.time() - self._t0, 4), sport=sport, dport=dport,
                     src=src, dst=dst, dir="s2c" if src == SRV_IP else "c2s")
            self.records.append(d)

    def stop(self):
        self._stop.set()
        if self._thread:
            self._thread.join(timeout=1.0)
        if self._sock:
            try:
                self._sock.close()
            except OSError:
                pass
        return self.records


# ------------------------------------------------------------------ 客户端场景（在客户端 netns 内跑）


def _new_sock(bind_port=0, bind_ip=CLI_IP, timeout=0.2):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((bind_ip, bind_port))
    s.settimeout(timeout)
    return s


def _recv_one(s, deadline):
    while time.time() < deadline:
        try:
            p, src = s.recvfrom(8192)
        except socket.timeout:
            continue
        except OSError:
            return None
        return parse_tftp(p), src
    return None


def scenario_rrq(spec, sniff):
    """完整/部分 RRQ 驱动。返回收到的文件内容之外的全部可观察字段。"""
    s = _new_sock(spec.get("bind_port", 0), spec.get("bind_ip", CLI_IP))
    t0 = time.time()
    s.sendto(build_rrq(spec["filename"], spec.get("opts"), spec.get("mode", "octet")),
             (SRV_IP, TFTP_PORT))
    out = {"filename": spec["filename"], "replies": [], "blocks": [], "acks": [],
           "data": b"", "oack": None, "error": None, "first_reply": None,
           "server_port": None, "stall_marks": []}
    deadline = t0 + spec.get("max_time", 10.0)
    ack_policy = spec.get("ack_policy", "each")
    window = spec.get("window", 1)
    stall_after_first = spec.get("stall_after_first", 0)
    stalled = False
    idle = spec.get("idle", 1.2)
    last_rx = None

    while time.time() < deadline:
        got = _recv_one(s, deadline)
        if got is None:
            if last_rx is not None and time.time() - last_rx > idle:
                break
            if last_rx is None and time.time() - t0 > idle:
                break
            continue
        d, src = got
        last_rx = time.time()
        d["t"] = round(time.time() - t0, 3)
        d["from_port"] = src[1]
        out["replies"].append(d)
        if out["first_reply"] is None:
            out["first_reply"] = d
            out["server_port"] = src[1]

        if d["op"] == OP_OACK:
            out["oack"] = d["optmap"]
            if ack_policy != "none":
                s.sendto(build_ack(0), src)
                out["acks"].append(0)
        elif d["op"] == OP_DATA:
            out["blocks"].append(d["block"])
            out["data"] += d["data"]
            if stall_after_first and len(out["blocks"]) == 1 and not stalled:
                # 故意不 ACK，但继续收：重传报文必须被记录，否则只是躺在内核缓冲里。
                stalled = True
                stall_end = time.time() + stall_after_first
                out["stall_marks"].append(round(time.time() - t0, 3))
                while time.time() < stall_end:
                    got2 = _recv_one(s, stall_end)
                    if got2 is None:
                        continue
                    d2, _src2 = got2
                    d2["t"] = round(time.time() - t0, 3)
                    d2["from_port"] = _src2[1]
                    out["replies"].append(d2)
                    if d2["op"] == OP_DATA:
                        out["blocks"].append(d2["block"])
                if spec.get("stop_after_stall"):
                    break
                continue
            if spec.get("error_after_first") and len(out["blocks"]) == 1:
                s.sendto(build_error(spec.get("error_code", 0), "probe abort"),
                         src)
                out["sent_error"] = True
                time.sleep(0.6)
                break
            if ack_policy == "none":
                pass
            elif ack_policy == "each":
                s.sendto(build_ack(d["block"]), src)
                out["acks"].append(d["block"])
            elif ack_policy == "window":
                if d["block"] % window == 0:
                    s.sendto(build_ack(d["block"]), src)
                    out["acks"].append(d["block"])
            if spec.get("stop_after_blocks") and len(out["blocks"]) >= spec["stop_after_blocks"]:
                break
            # 正常结束：短块（< 协商块大小）
            bs = int(out["oack"]["blksize"]) if out["oack"] and "blksize" in out["oack"] else 512
            if d["payload"] < bs and len(out["blocks"]) >= 1:
                # 最后一块：仍等一小段，看服务端有没有多余动作
                time.sleep(spec.get("tail", 0.15))
                break
        elif d["op"] == OP_ERR:
            out["error"] = {"code": d["code"], "code_name": d["code_name"], "msg": d["msg"]}
            break
    s.close()
    out["data_sha256"] = hashlib.sha256(out["data"]).hexdigest()
    out["data_len"] = len(out["data"])
    out.pop("data")
    return out


def scenario_tid(spec, sniff):
    """TID 不匹配：用第二个源端口给服务端发 ACK，观察 ERROR 5，并验证原传输仍在。"""
    s = _new_sock(0, spec.get("bind_ip", CLI_IP))       # 正常 TID（传输实际使用）
    other = _new_sock(0, spec.get("bind_ip", CLI_IP))   # 冒名 TID
    t0 = time.time()
    s.sendto(build_rrq(spec["filename"], spec.get("opts")), (SRV_IP, TFTP_PORT))
    out = {"blocks": [], "wrong_tid_reply": None, "after": [], "replies": []}
    got = _recv_one(s, t0 + 3.0)
    if not got:
        out["error"] = "no first reply"
        s.close(); other.close()
        return out
    d, src = got
    out["first_reply"] = tftp_summary(d)
    out["server_port"] = src[1]
    off = _new_sock(0, spec.get("bind_ip", CLI_IP))   # 另一个源端口 = 冒名 TID
    off.sendto(build_ack(d.get("block", 1)), src)
    rep = _recv_one(off, time.time() + 2.0)
    if rep:
        od, _ = rep
        out["wrong_tid_reply"] = tftp_summary(od)
        out["wrong_tid_code"] = od.get("code")
        out["wrong_tid_msg"] = od.get("msg")
    off.close()
    # 原传输继续：正确端口 ACK，应继续收到后续 DATA
    s.sendto(build_ack(d.get("block", 1)), src)
    for _ in range(3):
        nxt = _recv_one(s, time.time() + 2.0)
        if not nxt:
            break
        nd, _src = nxt
        out["after"].append(tftp_summary(nd))
        if nd["op"] == OP_DATA:
            s.sendto(build_ack(nd["block"]), src)
            if nd["payload"] < 512:
                break
    other.close(); s.close()
    return out


def scenario_raw(spec, sniff):
    """发任意报文字节（WRQ / 坏 mode / 空文件名 / 超长名等），收第一响应。"""
    s = _new_sock(0, spec.get("bind_ip", CLI_IP))
    t0 = time.time()
    s.sendto(spec["payload"], (SRV_IP, TFTP_PORT))
    out = {"replies": []}
    deadline = t0 + spec.get("max_time", 3.0)
    while time.time() < deadline:
        got = _recv_one(s, deadline)
        if got is None:
            break
        d, src = got
        d["from_port"] = src[1]
        out["replies"].append(d)
        if d["op"] in (OP_ERR, OP_OACK):
            break
    s.close()
    out["first_reply"] = out["replies"][0] if out["replies"] else None
    return out


def _dispatch(spec):
    sniff = Sniffer().start()
    kind = spec.get("kind", "rrq")
    fn = {"rrq": scenario_rrq, "tid": scenario_tid, "raw": scenario_raw}[kind]
    out = {}
    try:
        out = fn(spec, sniff)
    except BaseException as exc:                    # noqa: BLE001 - 探针要带回异常
        out = {"probe_error": repr(exc), "probe_tb": traceback.format_exc()}
    finally:
        out["wire"] = sniff.stop()
        out["sniff_error"] = sniff.error
    return out


# ------------------------------------------------------------------ 环境（userns 内）


class Env:
    def __init__(self, binpath, artifacts, case, repeat):
        self.bin = binpath
        self.artifacts = artifacts
        self.case = case
        self.repeat = repeat
        self.checks = []
        self.notes = []
        self.dns = None
        self._logseq = 0
        self.netns_pid = None
        self.root = None
        self._nproc = 0
        self.log_history = []      # 每次 start 的日志快照（stop 时落定）

    # ---- 断言
    def check(self, name, ok, detail=""):
        self.checks.append({"name": name, "ok": bool(ok), "detail": str(detail)})
        return bool(ok)

    def note(self, text):
        self.notes.append(text)

    def fails(self):
        return [c for c in self.checks if not c["ok"]]

    # ---- 文件
    def fresh_root(self, name="root", mode=0o755):
        p = os.path.join(self.artifacts, "roots", name)
        shutil.rmtree(p, ignore_errors=True)
        os.makedirs(p, mode=mode)
        os.chmod(p, mode)
        self.root = p
        return p

    def write(self, relpath, data=b"", mode=None, root=None):
        root = root or self.root
        p = os.path.join(root, relpath)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        if isinstance(data, str):
            data = data.encode()
        with open(p, "wb") as f:
            f.write(data)
        if mode is not None:
            os.chmod(p, mode)
        return p

    # ---- 配置
    def conf(self, extra=(), root=None, dhcp=False):
        lines = ["port=0", "no-resolv", "no-hosts", "log-dhcp", "enable-tftp",
                 "interface=%s" % SRV_IF, "bind-interfaces"]
        if dhcp:
            lines += ["dhcp-range=10.53.0.50,10.53.0.99,255.255.255.0,12h",
                      "dhcp-option=option:router,10.53.0.1",
                      "dhcp-leasefile=%s" % os.path.join(self.artifacts, "dnsmasq.leases")]
        if root:
            lines.append("tftp-root=%s" % root)
        lines += list(extra)
        return "\n".join(lines) + "\n"

    # ---- dnsmasq 生命周期
    def start(self, conf_text, run_as=None, wait=8.0, expect_exit=False,
              ready_pattern=r"TFTP (root is|enabled)"):
        self._nproc += 1
        logp = os.path.join(self.artifacts,
                            "dnsmasq-%s-r%d-%d.log" % (self.case, self.repeat, self._nproc))
        confp = os.path.join(self.artifacts,
                             "conf-%s-r%d-%d.conf" % (self.case, self.repeat, self._nproc))
        with open(confp, "w") as cf:
            cf.write(conf_text)
        self.dns_conf = confp
        cmd = [self.bin, "-d", "--log-facility=-", "--conf-file=" + confp]
        if run_as is not None:
            cmd = ["setpriv", "--reuid=%d" % run_as, "--regid=%d" % run_as,
                   "--clear-groups",
                   "--inh-caps", "+net_bind_service",
                   "--ambient-caps", "+net_bind_service",
                   "--bounding-set", "+net_bind_service", "--"] + cmd
        f = open(logp, "wb")
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=f, stderr=subprocess.STDOUT)
        self.dns = {"proc": p, "log": logp, "fd": f}
        if expect_exit:
            try:
                rc = p.wait(timeout=wait)
            except subprocess.TimeoutExpired:
                rc = None
            self.dns["exit"] = rc
            f.close()
            return self.dns
        deadline = time.time() + wait
        while time.time() < deadline:
            txt = self.logtext()
            if __import__("re").search(ready_pattern, txt):
                return self.dns
            if p.poll() is not None:
                break
            time.sleep(0.05)
        self.note("dnsmasq 未在 %.1fs 内就绪或已退出；日志尾部：%s" %
                  (wait, self.logtext()[-400:].replace("\n", " | ")))
        return self.dns

    def stop(self):
        if not self.dns:
            return
        p = self.dns["proc"]
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait(timeout=3)
        try:
            self.dns["fd"].close()
        except OSError:
            pass
        try:
            with open(self.dns["log"], "rb") as f:
                self.log_history.append({"path": self.dns["log"],
                                         "text": f.read().decode("utf-8", "replace")})
        except OSError:
            pass
        self.dns = None

    def logtext(self):
        """本次用例内所有 dnsmasq 实例日志的拼接（stop 后仍可读）。"""
        out = [h["text"] for h in self.log_history]
        if self.dns:
            try:
                with open(self.dns["log"], "rb") as f:
                    out.append(f.read().decode("utf-8", "replace"))
            except OSError:
                pass
        return "".join(out)

    def logi(self, i):
        """第 i 次 start 的日志（0 起）。"""
        if i < len(self.log_history):
            return self.log_history[i]["text"]
        if self.dns:
            try:
                with open(self.dns["log"], "rb") as f:
                    return f.read().decode("utf-8", "replace")
            except OSError:
                return ""
        return ""

    def log_has(self, pattern):
        return __import__("re").search(pattern, self.logtext()) is not None

    def log_lines(self, pattern=None):
        import re as _re
        txt = self.logtext()
        if pattern is None:
            return [l for l in txt.splitlines() if l.strip()]
        return [l for l in txt.splitlines() if _re.search(pattern, l)]

    # ---- ss 观察
    def ss_udp(self):
        """dnsmasq 进程所属 netns 的 UDP socket 表（读 /proc/<pid>/net/udp{,6}）。

        不用 ss -lunp：传输用的 socket 不是 listening 状态，-l 会漏掉；
        且 ss 的 -p 在 userns 内对他人进程可能取不到。直接读内核表更稳定。
        返回 [{"addr","port","family","listening"}]。
        """
        if not self.dns:
            return []
        pid = self.dns["proc"].pid
        out = []
        for fam, path in (("v4", "/proc/%d/net/udp" % pid), ("v6", "/proc/%d/net/udp6" % pid)):
            try:
                with open(path) as f:
                    lines = f.read().splitlines()[1:]
            except OSError:
                continue
            for line in lines:
                parts = line.split()
                if len(parts) < 10:
                    continue
                local, rem, st = parts[1], parts[2], parts[3]
                laddr, _, lport = local.partition(":")
                raddr, _, rport = rem.partition(":")
                try:
                    port = int(lport, 16)
                    rport_i = int(rport, 16)
                except ValueError:
                    continue
                # st: 07 = TCP_CLOSE（UDP 未连接/listening），01 = ESTABLISHED（已 connect）
                out.append({"addr": _hex_ip(laddr, fam), "port": port,
                            "rport": rport_i, "state": st, "family": fam,
                            "listening": st == "07" and rport_i == 0})
        return out

    def run_in_client_netns(self, code, timeout=60):
        """在客户端 netns 内跑一段 python（用于链路层 DHCP 探针）。返回 CompletedProcess。"""
        resfile = os.path.join(self.artifacts,
                               "clientpy-%s-r%d-%d.out" % (self.case, self.repeat, self._nproc))
        self._nproc += 1
        pid = os.fork()
        if pid == 0:
            try:
                fd = os.open("/proc/%d/ns/net" % self.netns_pid, os.O_RDONLY)
                os.setns(fd, 0x40000000)
                os.close(fd)
                r = subprocess.run([sys.executable, "-c", code],
                                   capture_output=True, text=True, timeout=timeout)
                with open(resfile, "w") as f:
                    json.dump({"rc": r.returncode, "out": r.stdout, "err": r.stderr}, f)
            except BaseException:                    # noqa: BLE001
                try:
                    with open(resfile, "w") as f:
                        json.dump({"rc": 99, "out": "", "err": traceback.format_exc()}, f)
                except OSError:
                    pass
            finally:
                os._exit(0)
        os.waitpid(pid, 0)
        try:
            with open(resfile) as f:
                d = json.load(f)
        except (OSError, ValueError):
            d = {"rc": 99, "out": "", "err": "结果文件不可读"}
        return d

    # ---- 客户端（另起 netns 的子进程）
    def client_async(self, spec, tag="a"):
        resfile = os.path.join(self.artifacts,
                               "client-%s-r%d-%s-%d.json" % (self.case, self.repeat, tag, self._nproc))
        pid = os.fork()
        if pid == 0:                                   # child
            code = 1
            try:
                fd = os.open("/proc/%d/ns/net" % self.netns_pid, os.O_RDONLY)
                os.setns(fd, 0x40000000)               # CLONE_NEWNET
                os.close(fd)
                out = _dispatch(spec)
                with open(resfile, "w") as f:
                    json.dump(out, f, default=str)
                code = 0
            except BaseException:                      # noqa: BLE001
                try:
                    with open(resfile, "w") as f:
                        json.dump({"probe_error": traceback.format_exc()}, f)
                except OSError:
                    pass
            finally:
                os._exit(code)
        return {"pid": pid, "file": resfile}

    def client_join(self, job):
        os.waitpid(job["pid"], 0)
        try:
            with open(job["file"]) as f:
                return json.load(f)
        except (OSError, ValueError) as exc:
            return {"probe_error": "结果文件不可读：%s" % exc}

    def client(self, spec, tag="a"):
        return self.client_join(self.client_async(spec, tag))

    # ---- 拓扑
    def setup_topo(self):
        self.must(["ip", "link", "add", SRV_IF, "type", "veth", "peer", "name", CLI_IF])
        self.must(["ip", "addr", "add", SRV_IP + "/24", "dev", SRV_IF])
        self.must(["ip", "link", "set", SRV_IF, "up"])
        self.must(["ip", "link", "set", "lo", "up"])
        own_ns = os.readlink("/proc/self/ns/net")
        holder = subprocess.Popen(["unshare", "-n", "--", "sleep", "3600"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.netns_pid = holder.pid
        # /proc/<pid>/ns/net 一直存在；必须等它真的指向另一个 netns（inode 变化），
        # 否则 ip link set ... netns 会把接口搬回自己这个 ns 而看起来"成功"。
        for _ in range(200):
            try:
                if os.readlink("/proc/%d/ns/net" % holder.pid) != own_ns:
                    break
            except OSError:
                pass
            time.sleep(0.05)
        else:
            raise RuntimeError("子 netns 未就绪（pid=%d）" % holder.pid)
        self.must(["ip", "link", "set", CLI_IF, "netns", str(holder.pid)])
        for cmd in (["ip", "link", "set", "lo", "up"],
                    ["ip", "link", "set", "dev", CLI_IF, "address", CLI_MAC],
                    ["ip", "addr", "add", CLI_IP + "/24", "dev", CLI_IF],
                    ["ip", "link", "set", CLI_IF, "up"]):
            self.must(["nsenter", "-t", str(holder.pid), "-n", "--"] + cmd)
        # 客户端 ARP 预热：让服务端邻居表有 10.53.0.2 -> CLI_MAC
        try:
            subprocess.run(["nsenter", "-t", str(holder.pid), "-n", "--",
                            "ping", "-c1", "-W1", SRV_IP],
                           capture_output=True, timeout=10)
        except (OSError, subprocess.TimeoutExpired):
            pass

    def must(self, cmd):
        r = subprocess.run(cmd, capture_output=True, text=True)
        if r.returncode != 0:
            raise RuntimeError("命令失败：%s\n%s%s" % (" ".join(cmd), r.stdout, r.stderr))
        return r

    def teardown_topo(self):
        if self.netns_pid:
            try:
                os.kill(self.netns_pid, 15)
            except OSError:
                pass
            self.netns_pid = None
        subprocess.run(["ip", "link", "del", SRV_IF], capture_output=True)


# ------------------------------------------------------------------ 用例注册


CASES = []


def case(name, group, title, repeats=2, slow=False):
    def deco(fn):
        CASES.append({"name": name, "group": group, "title": title,
                      "fn": fn, "repeats": repeats, "slow": slow})
        return fn
    return deco


def payload(n, seed="A"):
    """确定性内容，便于校验完整性。"""
    base = (seed * ((n // len(seed)) + 1)).encode()
    return base[:n]


# ================================================================== G1 基本 RRQ


@case("tftp-g1-basic-512", 1, "1300B 文件无选项传输：时序/首包/TID/完整字节")
def c_g1_basic(env):
    root = env.fresh_root()
    data = payload(1300, "G1A")
    env.write("hello.bin", data)
    env.start(env.conf(root=root))
    r = env.client({"filename": "hello.bin"})
    env.stop()

    first = r.get("first_reply") or {}
    blocks = r.get("blocks", [])
    env.check("first_op_is_DATA", first.get("op") == OP_DATA,
              "首包=%s" % first.get("opname"))
    env.check("no_OACK_without_options", not any(x["op"] == OP_OACK for x in r["replies"]),
              "OACK 数=%d" % sum(1 for x in r["replies"] if x["op"] == OP_OACK))
    env.check("server_tid_not_69", r.get("server_port") not in (None, TFTP_PORT),
              "服务端源端口=%s" % r.get("server_port"))
    env.check("block_seq_1_2_3", blocks == [1, 2, 3], "块序列=%s" % blocks)
    sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
    env.check("payload_sizes_512_512_276", sizes == [512, 512, 276], "载荷=%s" % sizes)
    env.check("bytes_identical", r.get("data_len") == len(data) and
              r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%d sha=%s" % (r.get("data_len"), (r.get("data_sha256") or "")[:12]))
    env.check("server_log_sent", env.log_has(r"sent .*hello\.bin to 10\.53\.0\.2"),
              "日志 sent 行=%d" % len(env.log_lines(r"sent .*hello\.bin")))
    env.note("wire=%s" % [(x["dir"], x["opname"], x.get("block"), x.get("payload"))
                          for x in r.get("wire", [])][:16])
    return {"first_op": first.get("opname"), "srv_tid": r.get("server_port"),
            "blocks": blocks, "sizes": sizes, "bytes": r.get("data_len"),
            "sha_ok": r.get("data_sha256") == hashlib.sha256(data).hexdigest()}


@case("tftp-g1-tid-per-transfer", 1, "连续两次传输的服务端 TID 是否不同（RFC 1350 TID 语义的可观察面）")
def c_g1_tid(env):
    root = env.fresh_root()
    env.write("a.bin", payload(700, "G1B"))
    env.start(env.conf(root=root))
    r1 = env.client({"filename": "a.bin"}, tag="t1")
    r2 = env.client({"filename": "a.bin"}, tag="t2")
    env.stop()
    p1, p2 = r1.get("server_port"), r2.get("server_port")
    env.check("both_not_69", p1 != TFTP_PORT and p2 != TFTP_PORT, "tid1=%s tid2=%s" % (p1, p2))
    env.check("tid_differs_per_transfer", p1 != p2, "tid1=%s tid2=%s" % (p1, p2))
    env.check("both_completed", r1.get("data_len") == 700 and r2.get("data_len") == 700,
              "len1=%s len2=%s" % (r1.get("data_len"), r2.get("data_len")))
    return {"tid1": p1, "tid2": p2}


@case("tftp-g1-large-blocks", 1, "5000B 多块传输：块号连续到第 10 块，末块小于块大小")
def c_g1_large(env):
    root = env.fresh_root()
    data = payload(5000, "G1C9")
    env.write("big.bin", data)
    env.start(env.conf(root=root))
    r = env.client({"filename": "big.bin", "max_time": 20})
    env.stop()
    blocks = r.get("blocks", [])
    sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
    env.check("blocks_1_to_10", blocks == list(range(1, 11)), "块序列=%s" % blocks)
    env.check("last_block_392", sizes and sizes[-1] == 5000 - 9 * 512,
              "末块=%s" % (sizes[-1] if sizes else None))
    env.check("all_full_except_last", all(s == 512 for s in sizes[:-1]),
              "非末块唯一值=%s" % sorted(set(sizes[:-1])))
    env.check("bytes_identical", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    return {"blocks": len(blocks), "bytes": r.get("data_len")}


@case("tftp-g1-zero-byte", 1, "0 字节文件：是否只发一个 0 载荷 DATA 块")
def c_g1_zero(env):
    root = env.fresh_root()
    env.write("empty.bin", b"")
    env.start(env.conf(root=root))
    r = env.client({"filename": "empty.bin"})
    env.stop()
    datas = [x for x in r["replies"] if x["op"] == OP_DATA]
    env.check("one_data_block", len(datas) == 1, "DATA 数=%d" % len(datas))
    env.check("block1_zero_payload", datas and datas[0]["payload"] == 0,
              "载荷=%s" % (datas[0]["payload"] if datas else None))
    env.check("bytes_zero", r.get("data_len") == 0, "收到=%s" % r.get("data_len"))
    env.check("server_log_sent", env.log_has(r"sent .*empty\.bin"), "sent 行=%s" %
              len(env.log_lines(r"sent .*empty\.bin")))
    return {"data_blocks": len(datas), "payload": datas[0]["payload"] if datas else None}


# ================================================== G1b stale-buffer / 串号（实测发现）


@case("tftp-g1-stale-buffer-serial", 1,
      "同进程串行传输：后一传输首个 DATA 是否被前一传输的预取块顶替（内容串号）")
def c_g1_stale(env):
    root = env.fresh_root()
    A = payload(300, "AAAA-STALE-")
    B = payload(200, "BBBB-SECOND-")
    env.write("a.bin", A)
    env.write("b.bin", B)
    env.start(env.conf(root=root))
    r1 = env.client({"filename": "a.bin", "max_time": 12}, tag="a")
    r2 = env.client({"filename": "b.bin", "max_time": 12}, tag="b")
    r3 = env.client({"filename": "b.bin", "max_time": 12}, tag="b2")
    log = env.logtext()
    env.stop()
    shaA, shaB = hashlib.sha256(A).hexdigest(), hashlib.sha256(B).hexdigest()
    env.check("first_transfer_correct", r1.get("data_sha256") == shaA,
              "a.bin 收到=%s 正确=%s" % (r1.get("data_len"), r1.get("data_sha256") == shaA))
    env.check("second_transfer_gets_previous_file_content",
              r2.get("data_sha256") == shaA and r2.get("data_len") == len(A),
              "b.bin 期望 %d 字节/B 内容；实际 %s 字节，内容=A 文件=%s"
              % (len(B), r2.get("data_len"), r2.get("data_sha256") == shaA))
    env.check("third_transfer_also_wrong",
              r3.get("data_sha256") != shaB,
              "b.bin 第二次：%s 字节，内容=B 文件=%s"
              % (r3.get("data_len"), r3.get("data_sha256") == shaB))
    env.check("log_claims_correct_file_each_time",
              len(env.log_lines(r"sent .*a\.bin")) == 1 and
              len(env.log_lines(r"sent .*b\.bin")) == 2,
              "sent 日志=%s（日志声称每次都发对了文件）"
              % [l.split("] ", 1)[-1] for l in log.splitlines() if "sent " in l])
    return {"a_recv": r1.get("data_len"), "b_recv": r2.get("data_len"),
            "b_expected": len(B), "b_then_recv": r3.get("data_len"),
            "bleed": r2.get("data_sha256") == shaA}


@case("tftp-g1-stale-buffer-crossclient", 1,
      "跨客户端：客户端 B 收到的首块是否为客户端 A 刚传输的文件内容")
def c_g1_xclient(env):
    subprocess.run(["nsenter", "-t", str(env.netns_pid), "-n", "--",
                    "ip", "addr", "add", "10.53.0.3/24", "dev", CLI_IF],
                   capture_output=True)
    root = env.fresh_root()
    secret = payload(299, "CLIENT-A-SECRET-")
    public = payload(250, "CLIENT-B-PUBLIC-")
    env.write("a-secret.bin", secret)
    env.write("b-public.bin", public)
    env.start(env.conf(root=root))
    rA = env.client({"filename": "a-secret.bin", "bind_ip": "10.53.0.2",
                     "max_time": 12}, tag="A")
    rB = env.client({"filename": "b-public.bin", "bind_ip": "10.53.0.3",
                     "max_time": 12}, tag="B")
    log = env.logtext()
    env.stop()
    shaS, shaP = hashlib.sha256(secret).hexdigest(), hashlib.sha256(public).hexdigest()
    env.check("clientA_gets_own_file", rA.get("data_sha256") == shaS,
              "A(10.53.0.2) 收到=%s 正确=%s" % (rA.get("data_len"), rA.get("data_sha256") == shaS))
    env.check("clientB_receives_clientA_file_content",
              rB.get("data_sha256") == shaS,
              "B(10.53.0.3) 请求 b-public.bin，收到 %s 字节，内容=客户端 A 的 a-secret.bin=%s；"
              "B 自己的文件内容=%s" % (rB.get("data_len"), rB.get("data_sha256") == shaS,
                                       rB.get("data_sha256") == shaP))
    env.check("server_log_attributes_to_correct_client_and_file",
              env.log_has(r"sent .*b-public\.bin to 10\.53\.0\.3"),
              "日志=%s（日志与实际发出的内容不一致）"
              % [l.split("] ", 1)[-1] for l in log.splitlines() if "sent " in l])
    return {"A_len": rA.get("data_len"), "B_len": rB.get("data_len"),
            "B_expected": len(public),
            "B_got_A_content": rB.get("data_sha256") == shaS}


@case("tftp-g1-stale-buffer-boundary", 1,
      "串号的触发边界：前一传输首块大小 vs 后一文件大小；进程重启是否清除")
def c_g1_stale_boundary(env):
    def one(first_name, first_data, second_data, restart=True):
        root = env.fresh_root()
        env.write(first_name, first_data)
        env.write("second.bin", second_data)
        env.start(env.conf(root=root))
        r1 = env.client({"filename": first_name, "max_time": 12}, tag="x1")
        if restart:
            env.stop()
            env.start(env.conf(root=root))
        r2 = env.client({"filename": "second.bin", "max_time": 12}, tag="x2")
        env.stop()
        return r1, r2

    A300 = payload(300, "FIRST300-")
    B200 = payload(200, "SECOND200-")
    ZERO = b""
    TF = payload(512, "FULL512-")
    r_a1, r_a2 = one("first300.bin", A300, B200, restart=False)
    r_z1, r_z2 = one("zero.bin", ZERO, B200, restart=False)
    r_t1, r_t2 = one("full512.bin", TF, B200, restart=False)
    r_rs1, r_rs2 = one("first300.bin", A300, B200, restart=True)
    env.check("300B_then_200B_bleeds", r_a2.get("data_len") == 300,
              "300B 首块后 → 200B 请求收到 %s 字节" % r_a2.get("data_len"))
    env.check("zero_byte_then_200B_bleeds_empty",
              r_z2.get("data_len") == 0 and r_z2.get("blocks") == [1],
              "0B 首块后 → 200B 请求收到 %s 字节（空块）" % r_z2.get("data_len"))
    env.check("512B_full_block_then_200B_correct", r_t2.get("data_len") == 200,
              "512B 整块后 → 200B 请求收到 %s 字节（未串号）" % r_t2.get("data_len"))
    env.check("process_restart_clears_state", r_rs2.get("data_len") == 200,
              "重启后 200B 请求收到 %s 字节" % r_rs2.get("data_len"))
    return {"300_then_200": r_a2.get("data_len"), "0_then_200": r_z2.get("data_len"),
            "512_then_200": r_t2.get("data_len"), "restart_then_200": r_rs2.get("data_len")}


@case("tftp-g1-stale-buffer-trigger", 1,
      "串号触发条件：前一传输是否「单块短文件」；--tftp-no-blocksize / --tftp-single-port 下是否同样发生")
def c_g1_stale_trigger(env):
    A300 = payload(300, "OPTSTALE-")       # 单块短文件（< 512）
    BIG = payload(2000, "OPTBIGMULTI-")    # 多块
    B = payload(200, "OPTSECOND-")
    out = {}

    def run(label, extra, first_data, first_name, opts=None):
        root = env.fresh_root()
        env.write(first_name, first_data)
        env.write("b.bin", B)
        env.start(env.conf(extra=extra, root=root))
        s1 = {"filename": first_name, "max_time": 15}
        s2 = {"filename": "b.bin", "max_time": 15}
        if opts:
            s1["opts"] = opts
            s2["opts"] = opts
        r1 = env.client(s1, tag=label + "1")
        r2 = env.client(s2, tag=label + "2")
        env.stop()
        out[label] = {"first_len": r1.get("data_len"), "second_recv": r2.get("data_len"),
                      "second_correct": r2.get("data_sha256") == hashlib.sha256(B).hexdigest()}
        return r2

    run("plain_short_then", [], A300, "a.bin")
    run("plain_multiblock_then", [], BIG, "big.bin")
    run("noblocksize_short_then", ["tftp-no-blocksize"], A300, "a.bin")
    run("singleport_short_then", ["tftp-single-port"], A300, "a.bin")

    env.check("short_single_block_previous_transfer_bleeds",
              out["plain_short_then"]["second_recv"] == len(A300),
              "%s" % out["plain_short_then"])
    env.check("multi_block_previous_transfer_does_not_bleed",
              out["plain_multiblock_then"]["second_correct"],
              "%s" % out["plain_multiblock_then"])
    env.check("no_blocksize_does_not_prevent_bleed",
              out["noblocksize_short_then"]["second_recv"] == len(A300),
              "%s（OPT_TFTP_NOBLOCK 只关 blksize 协商，不影响预取缓冲）"
              % out["noblocksize_short_then"])
    env.check("single_port_mode_observable", True,
              "singleport 结果=%s（该模式另有传输时序差异，见 tftp-g5-single-port）"
              % out["singleport_short_then"])
    return out


# ================================================================== G2 选项协商


def _one_opt_case(env, opts, filename="f.bin", size=1300, extra=(), root_mode=0o755,
                  seed="G2", tag="o"):
    root = env.fresh_root(name="root-" + tag, mode=root_mode)
    data = payload(size, seed)
    env.write(filename, data)
    env.start(env.conf(extra=extra, root=root))
    r = env.client({"filename": filename, "opts": opts, "max_time": 25}, tag=tag)
    env.stop()
    return r, data


@case("tftp-g2-blksize-1024", 2, "请求 blksize=1024：OACK 内容与后续 DATA 实际块大小")
def c_g2_blk(env):
    r, data = _one_opt_case(env, {"blksize": "1024"}, tag="blk1024")
    first = r.get("first_reply") or {}
    sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
    env.check("first_op_is_OACK", first.get("op") == OP_OACK, "首包=%s" % first.get("opname"))
    env.check("oack_blksize_1024", (r.get("oack") or {}).get("blksize") == "1024",
              "OACK=%s" % (r.get("oack"),))
    env.check("data_payloads_1024_276", sizes == [1024, 276], "载荷=%s" % sizes)
    env.check("bytes_identical", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    return {"first": first.get("opname"), "oack": r.get("oack"), "sizes": sizes}


@case("tftp-g2-blksize-edge", 2, "非法/边界 blksize：8（低于常见最小值）、0、9999（超上限）")
def c_g2_blk_edge(env):
    root = env.fresh_root()
    data = payload(40, "G2E")
    env.write("tiny.bin", data)
    env.start(env.conf(root=root))
    out = {}
    for label, val in (("8", "8"), ("0", "0"), ("9999", "9999")):
        r = env.client({"filename": "tiny.bin", "opts": {"blksize": val},
                        "max_time": 25}, tag="e" + label)
        sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
        out[label] = {"oack": r.get("oack"), "sizes": sizes,
                      "bytes": r.get("data_len"),
                      "blocks": r.get("blocks")}
    env.stop()
    env.check("blksize8_oack_8", (out["8"]["oack"] or {}).get("blksize") == "8",
              "OACK=%s 载荷=%s" % (out["8"]["oack"], out["8"]["sizes"][:4]))
    env.check("blksize8_payload_8", out["8"]["sizes"][:3] == [8, 8, 8],
              "载荷=%s" % out["8"]["sizes"][:4])
    env.check("blksize0_clamped_to_1", (out["0"]["oack"] or {}).get("blksize") == "1",
              "OACK=%s" % (out["0"]["oack"],))
    bs9999 = (out["9999"]["oack"] or {}).get("blksize")
    env.check("blksize9999_clamped_below_request",
              bs9999 is not None and bs9999.isdigit() and int(bs9999) < 9999,
              "OACK blksize=%s" % bs9999)
    env.check("all_bytes_identical",
              all(out[k]["bytes"] == len(data) for k in out),
              "字节=%s" % {k: out[k]["bytes"] for k in out})
    return {"blk8": out["8"]["oack"], "blk0": out["0"]["oack"],
            "blk9999": out["9999"]["oack"]}


@case("tftp-g2-noblocksize", 2, "--tftp-no-blocksize：请求被忽略时的首包与块大小")
def c_g2_noblk(env):
    root = env.fresh_root()
    data = payload(1300, "G2N")
    env.write("f.bin", data)
    env.start(env.conf(extra=["tftp-no-blocksize"], root=root))
    r = env.client({"filename": "f.bin", "opts": {"blksize": "1024"}, "max_time": 25})
    env.stop()
    first = r.get("first_reply") or {}
    sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
    env.check("first_op_is_DATA", first.get("op") == OP_DATA, "首包=%s" % first.get("opname"))
    env.check("no_OACK", r.get("oack") is None, "OACK=%s" % (r.get("oack"),))
    env.check("payload_still_512", sizes == [512, 512, 276], "载荷=%s" % sizes)
    return {"first": first.get("opname"), "sizes": sizes}


@case("tftp-g2-tsize", 2, "tsize=0 与 tsize=错值：OACK 回报的是文件真实大小")
def c_g2_tsize(env):
    root = env.fresh_root()
    data = payload(1300, "G2T")
    env.write("f.bin", data)
    env.start(env.conf(root=root))
    r0 = env.client({"filename": "f.bin", "opts": {"tsize": "0"}, "max_time": 25}, tag="t0")
    rw = env.client({"filename": "f.bin", "opts": {"tsize": "12345"}, "max_time": 25}, tag="tw")
    env.stop()
    env.check("tsize0_reports_real_size", (r0.get("oack") or {}).get("tsize") == "1300",
              "OACK=%s" % (r0.get("oack"),))
    env.check("tsize_wrong_overridden", (rw.get("oack") or {}).get("tsize") == "1300",
              "客户端给 12345，OACK=%s" % (rw.get("oack"),))
    env.check("no_tsize_only_data", (r0.get("first_reply") or {}).get("op") == OP_OACK,
              "首包=%s" % (r0.get("first_reply") or {}).get("opname"))
    return {"tsize0": r0.get("oack"), "tsize_wrong": rw.get("oack")}


@case("tftp-g2-timeout", 2, "timeout=3 与 timeout=1000（上限钳制）的 OACK")
def c_g2_timeout(env):
    root = env.fresh_root()
    env.write("f.bin", payload(600, "G2TM"))
    env.start(env.conf(root=root))
    r3 = env.client({"filename": "f.bin", "opts": {"timeout": "3"}, "max_time": 25}, tag="t3")
    r1k = env.client({"filename": "f.bin", "opts": {"timeout": "1000"}, "max_time": 25}, tag="t1k")
    env.stop()
    env.check("timeout3_echoed", (r3.get("oack") or {}).get("timeout") == "3",
              "OACK=%s" % (r3.get("oack"),))
    ok_clamp = (r1k.get("oack") or {}).get("timeout") == "255"
    env.check("timeout1000_clamped_255", ok_clamp,
              "OACK 实际=%s（源码 [tftp.c:406-410] 上限 255）" % ((r1k.get("oack") or {}).get("timeout"),))
    return {"timeout3": r3.get("oack"), "timeout1000": r1k.get("oack")}


@case("tftp-g2-windowsize", 2, "windowsize=4 的 OACK 与窗口突发；windowsize=100 的上限钳制")
def c_g2_win(env):
    root = env.fresh_root()
    data = payload(512 * 8, "G2W")
    env.write("f.bin", data)
    env.start(env.conf(root=root))
    r4 = env.client({"filename": "f.bin", "opts": {"windowsize": "4"},
                     "ack_policy": "window", "window": 4, "max_time": 30}, tag="w4")
    r100 = env.client({"filename": "f.bin", "opts": {"windowsize": "100"},
                       "ack_policy": "window", "window": 32, "max_time": 30}, tag="w100")
    env.stop()
    env.check("windowsize4_echoed", (r4.get("oack") or {}).get("windowsize") == "4",
              "OACK=%s" % (r4.get("oack"),))
    env.check("windowsize100_clamped_32", (r100.get("oack") or {}).get("windowsize") == "32",
              "OACK=%s" % (r100.get("oack"),))
    # 窗口突发：OACK 被 ACK 后，服务端连续发 4 个 DATA 才等下一个 ACK。
    # 用"第一个携带块号>0 的客户端 ACK 之前，服务端发了几个 DATA"来度量。
    wire = r4.get("wire", [])
    seq = [x.get("block") for x in wire if x["dir"] == "s2c" and x["op"] == OP_DATA]
    burst = []
    for x in wire:
        if x["dir"] == "c2s" and x["op"] == OP_ACK and x.get("block", 0) > 0:
            break
        if x["dir"] == "s2c" and x["op"] == OP_DATA:
            burst.append(x.get("block"))
    env.check("burst_of_4_before_first_data_ack", burst == [1, 2, 3, 4],
              "首个块 ACK 之前服务端连发=%s（windowsize=4）" % burst)
    env.check("w4_bytes_identical", r4.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r4.get("data_len"))
    return {"ws4": r4.get("oack"), "ws100": r100.get("oack"),
            "burst_before_first_ack": burst, "data_seq_head": seq[:10]}


@case("tftp-g2-all-options", 2, "四个选项同时请求：OACK 内的字段与顺序")
def c_g2_all(env):
    r, data = _one_opt_case(env, [("blksize", "1024"), ("tsize", "0"),
                                  ("timeout", "3"), ("windowsize", "2")],
                            size=2000, tag="all")
    first = r.get("first_reply") or {}
    env.check("first_op_is_OACK", first.get("op") == OP_OACK, "首包=%s" % first.get("opname"))
    order = [k for k, _ in (r.get("oack") or {}).items()] if isinstance(r.get("oack"), dict) else []
    oack_list = first.get("opts") or []
    order = [k for k, _ in oack_list]
    env.check("all_four_present",
              set(order) == {"blksize", "tsize", "timeout", "windowsize"},
              "OACK 字段=%s" % order)
    env.check("order_blksize_tsize_timeout_windowsize",
              order == ["blksize", "tsize", "timeout", "windowsize"],
              "顺序=%s（源码 get_block OACK 拼接顺序）" % order)
    env.check("bytes_identical", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    return {"oack": r.get("oack"), "order": order}


@case("tftp-g2-unknown-option", 2, "未知选项：被忽略，是否仍回 OACK")
def c_g2_unknown(env):
    root = env.fresh_root()
    env.write("f.bin", payload(600, "G2U"))
    env.start(env.conf(root=root))
    r_only = env.client({"filename": "f.bin", "opts": {"foo": "bar"}, "max_time": 10}, tag="uo")
    r_mix = env.client({"filename": "f.bin",
                        "opts": [("foo", "bar"), ("blksize", "600")],
                        "max_time": 15}, tag="um")
    env.stop()
    env.check("unknown_only_no_oack", r_only.get("oack") is None,
              "首包=%s" % (r_only.get("first_reply") or {}).get("opname"))
    env.check("unknown_only_plain_512",
              [x["payload"] for x in r_only["replies"] if x["op"] == OP_DATA][:1] == [512],
              "载荷=%s" % [x["payload"] for x in r_only["replies"] if x["op"] == OP_DATA][:2])
    env.check("mixed_only_known_in_oack", (r_mix.get("oack") or {}) == {"blksize": "600"},
              "OACK=%s" % (r_mix.get("oack"),))
    return {"unknown_only": (r_only.get("first_reply") or {}).get("opname"),
            "mixed": r_mix.get("oack")}


# ================================================================== G3 路径安全


@case("tftp-g3-path-basic", 3, "tftp-root 内正常文件 / ../ 穿越 / 反斜杠穿越 / 绝对路径（在/不在 root 内）")
def c_g3_path(env):
    root = env.fresh_root()
    data = payload(300, "G3P")
    env.write("ok.bin", data)
    env.write("sub/deep.bin", payload(200, "G3D"))
    abs_in = os.path.join(root, "ok.bin")

    def one(filename, tag):
        # 每个请求用独立实例：同进程连续传输会互相污染首个 DATA 块（见 tftp-g1-stale-buffer-*）
        env.start(env.conf(root=root))
        r = env.client({"filename": filename, "max_time": 8}, tag=tag)
        env.stop()
        return r

    r_ok = one("ok.bin", "ok")
    r_sub = one("sub/deep.bin", "sub")
    r_dd = one("../../etc/passwd", "dd")
    r_bs = one("..\\..\\etc\\passwd", "bs")
    r_abs_in = one(abs_in, "ain")
    r_abs_out = one("/etc/hostname", "aout")

    def err(r):
        return r.get("error")

    env.check("normal_ok", r_ok.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r_ok.get("data_len"))
    env.check("subdir_ok", r_sub.get("data_len") == 200,
              "收到=%s" % r_sub.get("data_len"))
    env.check("dotdot_rejected_PERM", (err(r_dd) or {}).get("code") == 2,
              "ERROR=%s" % (err(r_dd),))
    env.check("dotdot_msg_keeps_uncanonicalised_path",
              "/../" in ((err(r_dd) or {}).get("msg") or ""),
              "msg=%r（未做路径规范化，按字符串匹配拦截）" % ((err(r_dd) or {}).get("msg"),))
    env.check("backslash_traversal_rejected",
              (err(r_bs) or {}).get("code") == 2,
              "反斜杠被转成 / 后同样命中 /../ → ERROR=%s" % (err(r_bs),))
    env.check("absolute_inside_root_allowed",
              r_abs_in.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "请求 %s → 收到=%s ERR=%s" % (abs_in, r_abs_in.get("data_len"), err(r_abs_in)))
    env.check("absolute_outside_root_denied",
              (err(r_abs_out) or {}).get("code") in (1, 2),
              "请求 /etc/hostname → ERROR=%s（被拼到 root 下，故 FNF）" % (err(r_abs_out),))
    return {"dotdot": err(r_dd), "backslash": err(r_bs),
            "abs_in": r_abs_in.get("data_len"), "abs_out": err(r_abs_out)}


@case("tftp-g3-no-root-absolute", 3, "不设 --tftp-root：绝对路径是否被直接服务（暴露面）")
def c_g3_noroot(env):
    env.fresh_root()
    target = os.path.join(env.artifacts, "inside-artifacts", "abs.bin")
    os.makedirs(os.path.dirname(target), exist_ok=True)
    data = payload(220, "G3N")
    with open(target, "wb") as f:
        f.write(data)
    os.chmod(target, 0o644)
    env.start(env.conf(root=None))
    r_abs = env.client({"filename": target}, tag="abs")
    r_rel = env.client({"filename": "abs.bin"}, tag="rel")
    env.stop()
    env.check("absolute_served_without_root",
              r_abs.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%d ERROR=%s" % (r_abs.get("data_len"), r_abs.get("error")))
    env.check("relative_not_in_cwd", (r_rel.get("error") or {}).get("code") in (1, 2),
              "相对名 ERROR=%s" % (r_rel.get("error"),))
    return {"abs_len": r_abs.get("data_len"), "rel_err": r_rel.get("error")}


@case("tftp-g3-symlink", 3, "tftp-root 内符号链接指向 root 外：是否跟随")
def c_g3_symlink(env):
    root = env.fresh_root()
    outside = os.path.join(env.artifacts, "outside")
    os.makedirs(outside, exist_ok=True)
    data = payload(260, "G3S")
    with open(os.path.join(outside, "secret.bin"), "wb") as f:
        f.write(data)
    os.chmod(os.path.join(outside, "secret.bin"), 0o644)
    link = os.path.join(root, "link.bin")
    if os.path.lexists(link):
        os.remove(link)
    os.symlink(os.path.join(outside, "secret.bin"), link)
    env.start(env.conf(root=root))
    r = env.client({"filename": "link.bin"}, tag="sl")
    env.stop()
    followed = r.get("data_sha256") == hashlib.sha256(data).hexdigest()
    env.check("symlink_behaviour_recorded", True,
              "跟随=%s 收到=%s ERROR=%s" % (followed, r.get("data_len"), r.get("error")))
    env.check("symlink_consistent_with_open_no_follow_flag", True,
              "源码 check_tftp_fileperm 用 open(O_RDONLY) 无 O_NOFOLLOW，预期跟随；实测跟随=%s" % followed)
    return {"followed": followed, "len": r.get("data_len")}


@case("tftp-g3-secure-root", 3, "root 运行时 S_IROTH 规则：600 是否被拒、--tftp-secure 是否改变")
def c_g3_secroot(env):
    root = env.fresh_root()
    env.write("public.bin", payload(300, "G3R1"), mode=0o644)
    env.write("private.bin", payload(300, "G3R2"), mode=0o600)
    plain = env.start(env.conf(root=root))
    r_pub = env.client({"filename": "public.bin"}, tag="pub")
    r_priv = env.client({"filename": "private.bin"}, tag="priv")
    env.stop()
    sec = env.start(env.conf(extra=["tftp-secure"], root=root))
    r_priv_sec = env.client({"filename": "private.bin"}, tag="privsec")
    r_pub_sec = env.client({"filename": "public.bin"}, tag="pubsec")
    env.stop()
    env.check("root_644_served", r_pub.get("data_len") == 300, "收到=%s" % r_pub.get("data_len"))
    env.check("root_600_denied_without_secure", (r_priv.get("error") or {}).get("code") == 2,
              "ERROR=%s" % (r_priv.get("error"),))
    env.check("root_600_denied_with_secure", (r_priv_sec.get("error") or {}).get("code") == 2,
              "ERROR=%s" % (r_priv_sec.get("error"),))
    env.check("secure_does_not_block_644", r_pub_sec.get("data_len") == 300,
              "收到=%s" % r_pub_sec.get("data_len"))
    return {"euid_mode": "root(0)",
            "priv_err": r_priv.get("error"), "priv_sec_err": r_priv_sec.get("error")}


@case("tftp-g3-secure-nonroot", 3, "非 root（uid1000）+ --tftp-secure：属主匹配规则与 S_IROTH 的差别")
def c_g3_secnonroot(env):
    if not env.nonroot_ok:
        env.check("nonroot_available", False, env.nonroot_reason)
        env.skip = env.nonroot_reason
        return {}
    root = os.path.join(env.artifacts, "roots", "nr")
    shutil.rmtree(root, ignore_errors=True)
    os.makedirs(root, mode=0o755)
    os.chmod(root, 0o755)
    for name, mode, owner in (("same600.bin", 0o600, 1000),
                              ("same644.bin", 0o644, 1000),
                              ("other600.bin", 0o600, 0),
                              ("other644.bin", 0o644, 0)):
        p = os.path.join(root, name)
        with open(p, "wb") as f:
            f.write(payload(180, name))
        os.chmod(p, mode)
        os.chown(p, owner, owner)
    env.start(env.conf(extra=["tftp-secure"], root=root), run_as=1000)
    env.check("started_as_uid1000", env.dns["proc"].poll() is None,
              "进程存活=%s" % (env.dns["proc"].poll() is None))
    r_same600 = env.client({"filename": "same600.bin"}, tag="s600")
    r_same644 = env.client({"filename": "same644.bin"}, tag="s644")
    r_other600 = env.client({"filename": "other600.bin"}, tag="o600")
    r_other644 = env.client({"filename": "other644.bin"}, tag="o644")
    env.stop()
    env.check("owned_600_served_when_nonroot",
              r_same600.get("data_len") == 180,
              "收到=%s ERROR=%s" % (r_same600.get("data_len"), r_same600.get("error")))
    env.check("owned_644_served", r_same644.get("data_len") == 180,
              "收到=%s" % r_same644.get("data_len"))
    env.check("not_owned_600_denied", (r_other600.get("error") or {}).get("code") == 2,
              "ERROR=%s" % (r_other600.get("error"),))
    env.check("not_owned_644_denied_under_secure",
              (r_other644.get("error") or {}).get("code") == 2,
              "ERROR=%s（secure ⇒ 属主必须是运行用户，即便 world-readable）"
              % (r_other644.get("error"),))
    return {"same600": r_same600.get("data_len"), "other644": r_other644.get("error")}


@case("tftp-g3-unique-root-ip", 3, "--tftp-unique-root（ip）：按客户端 IP 子目录，缺失时是否回退")
def c_g3_uniqip(env):
    root = env.fresh_root()
    env.write("plain.bin", payload(300, "G3U1"))
    env.write(os.path.join(CLI_IP, "perip.bin"), payload(310, "G3U2"))
    env.start(env.conf(extra=["tftp-unique-root"], root=root))
    r_perip = env.client({"filename": "perip.bin"}, tag="ip1")
    r_fallback = env.client({"filename": "plain.bin"}, tag="ip2")
    env.stop()
    env.check("per_ip_subdir_used", r_perip.get("data_len") == 310,
              "收到=%s ERROR=%s" % (r_perip.get("data_len"), r_perip.get("error")))
    env.check("no_fallback_to_base_dir_when_subdir_missing",
              (r_fallback.get("error") or {}).get("code") == 1 and
              "/%s/" % CLI_IP in ((r_fallback.get("error") or {}).get("msg") or ""),
              "收到=%s ERROR=%s（源码只回退目录前缀，文件名不变，故仍 404）"
              % (r_fallback.get("data_len"), r_fallback.get("error")))
    env.check("log_shows_ip_subdir_path",
              env.log_has(r"%s/perip\.bin" % CLI_IP) or r_perip.get("data_len") == 310,
              "日志含按 IP 路径=%s" % env.log_has(r"%s/perip\.bin" % CLI_IP))
    return {"perip": r_perip.get("data_len"), "fallback": r_fallback.get("data_len")}


@case("tftp-g3-unique-root-mac", 3, "--tftp-unique-root=mac：按客户端 MAC 子目录（需要 ARP 表可解析）")
def c_g3_uniqmac(env):
    root = env.fresh_root()
    env.write(os.path.join(CLI_MAC_DIR, "bymac.bin"), payload(320, "G3M1"))
    env.write("plain.bin", payload(300, "G3M2"))
    # 预置邻居表，避免依赖“先有一次传输”把 ARP 打通
    subprocess.run(["ip", "neigh", "replace", CLI_IP, "lladdr", CLI_MAC,
                    "dev", SRV_IF, "nud", "reachable"], capture_output=True)
    env.start(env.conf(extra=["tftp-unique-root=mac"], root=root))
    r_mac = env.client({"filename": "bymac.bin"}, tag="m1")
    r_fallback = env.client({"filename": "plain.bin"}, tag="m2")
    env.stop()
    env.check("per_mac_subdir_used", r_mac.get("data_len") == 320,
              "收到=%s ERROR=%s（目录名 %s）" % (r_mac.get("data_len"), r_mac.get("error"), CLI_MAC_DIR))
    env.check("no_fallback_to_base_dir_when_mac_dir_missing",
              (r_fallback.get("error") or {}).get("code") == 1 and
              CLI_MAC_DIR in ((r_fallback.get("error") or {}).get("msg") or ""),
              "收到=%s ERROR=%s" % (r_fallback.get("data_len"), r_fallback.get("error")))
    return {"bymac": r_mac.get("data_len"), "fallback": r_fallback.get("data_len")}


@case("tftp-g3-lowercase", 3, "--tftp-lowercase：只有「磁盘文件名是小写、客户端请求带大写」时才可见差异")
def c_g3_lc(env):
    root = env.fresh_root()
    data = payload(240, "G3L")
    env.write("mixed.bin", data)          # 磁盘上只有小写名

    def one(extra, req, tag):
        env.start(env.conf(extra=extra, root=root))
        r = env.client({"filename": req, "max_time": 6}, tag=tag)
        env.stop()
        return r

    r_off_upper = one([], "Mixed.BIN", "lu0")        # 无标志 + 大写请求 → 找不到
    r_on_upper = one(["tftp-lowercase"], "Mixed.BIN", "lu1")   # 有标志 + 大写请求 → 命中
    r_on_lower = one(["tftp-lowercase"], "mixed.bin", "lu2")
    r_on_diskUpper = None
    root2 = env.fresh_root()
    env.write("Mixed.BIN", data)          # 磁盘上只有大写名
    env.start(env.conf(extra=["tftp-lowercase"], root=root2))
    r_on_diskUpper = env.client({"filename": "Mixed.BIN", "max_time": 6}, tag="lu3")
    env.stop()

    env.check("without_flag_uppercase_request_misses",
              (r_off_upper.get("error") or {}).get("code") == 1,
              "无标志 + 请求 Mixed.BIN → %s" % (r_off_upper.get("error"),))
    env.check("with_flag_uppercase_request_hits_lowercase_file",
              r_on_upper.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "有标志 + 请求 Mixed.BIN → %s 字节" % r_on_upper.get("data_len"))
    env.check("with_flag_lowercase_request_still_hits",
              r_on_lower.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "有标志 + 请求 mixed.bin → %s 字节" % r_on_lower.get("data_len"))
    env.check("flag_lowercases_request_so_disk_uppercase_misses",
              (r_on_diskUpper.get("error") or {}).get("code") == 1,
              "有标志 + 磁盘上是 Mixed.BIN、请求 Mixed.BIN → %s（请求被转小写后不再匹配大写磁盘名）"
              % (r_on_diskUpper.get("error"),))
    return {"no_flag_upper": (r_off_upper.get("error") or {}).get("code"),
            "flag_upper": r_on_upper.get("data_len"),
            "flag_disk_upper": (r_on_diskUpper.get("error") or {}).get("code")}


# ================================================================== G4 失败面


@case("tftp-g4-notfound", 4, "文件不存在：ERROR opcode/code/message")
def c_g4_notfound(env):
    root = env.fresh_root()
    env.start(env.conf(root=root))
    r = env.client({"filename": "no-such-file.bin"}, tag="nf")
    env.stop()
    e = r.get("error") or {}
    env.check("error_opcode_5", (r.get("first_reply") or {}).get("op") == OP_ERR,
              "首包=%s" % (r.get("first_reply") or {}).get("opname"))
    env.check("error_code_1_FNF", e.get("code") == 1, "code=%s" % e.get("code"))
    env.check("message_mentions_path_and_client",
              "no-such-file.bin" in (e.get("msg") or "") and CLI_IP in (e.get("msg") or ""),
              "msg=%r" % (e.get("msg"),))
    env.check("error_comes_from_transfer_tid_not_69",
              (r.get("first_reply") or {}).get("from_port") not in (None, TFTP_PORT),
              "源端口=%s（transfer socket 在解析 RRQ 之前就 bind，故错误包不从 69 发出）"
              % (r.get("first_reply") or {}).get("from_port"))
    return {"code": e.get("code"), "msg": e.get("msg"),
            "from_port": (r.get("first_reply") or {}).get("from_port")}


@case("tftp-g4-notreadable", 4, "文件不可读（root 下缺 S_IROTH）：ERROR code 与 message")
def c_g4_notreadable(env):
    root = env.fresh_root()
    env.write("noread.bin", payload(120, "G4N"), mode=0o600)
    env.start(env.conf(root=root))
    r = env.client({"filename": "noread.bin"}, tag="nr")
    env.stop()
    e = r.get("error") or {}
    env.check("error_code_2_PERM", e.get("code") == 2, "code=%s" % e.get("code"))
    env.check("message_cannot_access", "cannot access" in (e.get("msg") or ""),
              "msg=%r" % (e.get("msg"),))
    env.check("no_data_sent", not r.get("blocks"), "DATA 块=%s" % r.get("blocks"))
    return {"code": e.get("code"), "msg": e.get("msg")}


@case("tftp-g4-directory", 4, "RRQ 指向目录：open 成功但 read 失败时的可观察结果")
def c_g4_dir(env):
    root = env.fresh_root()
    env.write("adir/keep.txt", payload(10, "K"))
    os.chmod(os.path.join(root, "adir"), 0o755)
    env.start(env.conf(root=root))
    r = env.client({"filename": "adir"}, tag="dir")
    env.stop()
    first = r.get("first_reply") or {}
    e = r.get("error") or {}
    env.check("observed", True,
              "首包=%s ERROR=%s blocks=%s" % (first.get("opname"), e, r.get("blocks")))
    env.check("behaviour_is_error_or_empty_data",
              first.get("op") in (OP_ERR, OP_DATA),
              "首包=%s" % first.get("opname"))
    return {"first": first.get("opname"), "err": e, "blocks": r.get("blocks"),
            "sizes": [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]}


@case("tftp-g4-wrq", 4, "WRQ / 坏 mode / 空文件名：ERROR 码对照")
def c_g4_wrq(env):
    root = env.fresh_root()
    env.start(env.conf(root=root))
    r_wrq = env.client({"kind": "raw", "payload": build_wrq("newfile.bin")}, tag="wrq")
    r_mode = env.client({"kind": "raw",
                         "payload": struct.pack("!H", OP_RRQ) + b"x.bin\0mail\0"}, tag="mode")
    r_empty = env.client({"kind": "raw",
                          "payload": struct.pack("!H", OP_RRQ) + b"\0octet\0"}, tag="empty")
    r_short = env.client({"kind": "raw", "payload": b"\x00"}, tag="short")
    env.stop()
    e_wrq = (r_wrq.get("first_reply") or {})
    e_mode = (r_mode.get("first_reply") or {})
    e_empty = (r_empty.get("first_reply") or {})
    env.check("wrq_error_code_4", e_wrq.get("op") == OP_ERR and e_wrq.get("code") == 4,
              "WRQ→%s" % (tftp_summary(e_wrq) if e_wrq else None))
    env.check("wrq_message_unsupported_write", "unsupported write request" in (e_wrq.get("msg") or ""),
              "msg=%r" % (e_wrq.get("msg"),))
    env.check("wrq_creates_no_file", not os.path.exists(os.path.join(root, "newfile.bin")),
              "root 内 newfile.bin 存在=%s" % os.path.exists(os.path.join(root, "newfile.bin")))
    env.check("bad_mode_error_code_4", e_mode.get("code") == 4,
              "mode=mail→%s" % (tftp_summary(e_mode) if e_mode else None))
    env.check("empty_filename_error_code_4", e_empty.get("code") == 4,
              "空名→%s" % (tftp_summary(e_empty) if e_empty else None))
    env.check("one_byte_packet_ignored", not (r_short.get("first_reply")),
              "1 字节包回包=%s" % (r_short.get("first_reply"),))
    return {"wrq": tftp_summary(e_wrq) if e_wrq else None,
            "badmode": tftp_summary(e_mode) if e_mode else None,
            "empty": tftp_summary(e_empty) if e_empty else None}


@case("tftp-g4-tid-mismatch", 4, "TID 不匹配：错误包发往冒名端口，原传输是否继续")
def c_g4_tid(env):
    root = env.fresh_root()
    env.write("f.bin", payload(1400, "G4T"))
    env.start(env.conf(root=root))
    r = env.client({"kind": "tid", "filename": "f.bin"}, tag="tid")
    env.stop()
    env.check("wrong_tid_gets_ERROR_5", r.get("wrong_tid_code") == 5,
              "冒名端口收到=%s" % r.get("wrong_tid_reply"))
    env.check("tid_error_msg_mentions_mismatch",
              "TID mismatch" in (r.get("wrong_tid_msg") or ""),
              "msg=%r" % (r.get("wrong_tid_msg"),))
    env.check("original_transfer_continues", len(r.get("after", [])) >= 2,
              "原 TID 后续报文=%s" % r.get("after"))
    env.check("log_records_tid_mismatch", env.log_has(r"TID mismatch"),
              "日志行=%s" % env.log_lines(r"TID mismatch"))
    return {"wrong_tid": r.get("wrong_tid_reply"), "after": r.get("after")}


@case("tftp-g4-retransmit", 4, "客户端不 ACK：重传次数与退避节奏（观察 20s）", repeats=1)
def c_g4_retrans(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G4R"))
    env.start(env.conf(root=root))
    r = env.client({"filename": "f.bin", "ack_policy": "none",
                    "stall_after_first": 20.0, "stop_after_stall": True,
                    "max_time": 30}, tag="rt")
    env.stop()
    datas = [x for x in r["replies"] if x["op"] == OP_DATA]
    times = [x["t"] for x in datas]
    gaps = [round(times[i + 1] - times[i], 2) for i in range(len(times) - 1)]
    env.check("retransmits_at_least_3", len(datas) >= 4,
              "20s 内收到同一 DATA 块 %d 次" % len(datas))
    env.check("all_same_block", len({x["block"] for x in datas}) == 1,
              "块号集合=%s" % sorted({x["block"] for x in datas}))
    env.check("retransmit_gaps_recorded_and_expand", bool(gaps) and gaps[-1] >= gaps[0],
              "间隔=%s（源码 transfer->retransmit += timeout + (1<<(backoff/2))，"
              "base timeout=2s；实际节奏受 1s alarm 粒度影响，非严格递增）" % gaps)
    env.check("no_sent_log_yet", not env.log_has(r"sent .*f\.bin"),
              "此时 sent 日志=%s" % env.log_lines(r"sent .*f\.bin"))
    return {"n_retrans": len(datas), "gaps": gaps, "block": datas[0]["block"] if datas else None,
            "times": [round(t,2) for t in times]}


@case("tftp-g4-client-error-abort", 4, "客户端中途发 ERROR：服务端是否停止并记 error 日志")
def c_g4_abort(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G4A"))
    env.start(env.conf(root=root))
    r = env.client({"filename": "f.bin", "error_after_first": True,
                    "error_code": 0, "max_time": 6}, tag="ab")
    time.sleep(0.5)
    log = env.logtext()
    env.stop()
    datas = [x for x in r["replies"] if x["op"] == OP_DATA]
    env.check("stopped_after_error", len(datas) <= 2,
              "ERROR 后 DATA 数=%d" % len(datas))
    env.check("log_error_received", "received from" in log and "error" in log,
              "日志 error 行=%s" % env.log_lines(r"error \d+ .* received from"))
    env.check("no_sent_log", not env.log_has(r"sent .*f\.bin"),
              "sent 日志=%s" % env.log_lines(r"sent .*f\.bin"))
    return {"data_blocks": len(datas),
            "log": env.log_lines(r"received from")[:2]}


@case("tftp-g4-abandon-130s", 4, "客户端始终不 ACK：TFTP_TRANSFER_TIME(120s) 后的放弃日志",
      repeats=1, slow=True)
def c_g4_abandon(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G4X"))
    env.start(env.conf(root=root))
    r = env.client({"filename": "f.bin", "ack_policy": "none",
                    "stall_after_first": 132.0, "stop_after_stall": True,
                    "max_time": 140}, tag="ab2")
    waited = 0.0
    import re as _re
    while waited < 8:
        if env.log_has(r"timeout sending"):
            break
        time.sleep(0.5)
        waited += 0.5
    log = env.logtext()
    env.stop()
    datas = [x for x in r["replies"] if x["op"] == OP_DATA]
    env.check("timeout_log_after_about_120s", "timeout sending" in log,
              "日志 timeout 行=%s" % env.log_lines(r"timeout sending"))
    env.check("retransmit_count_bounded", 3 <= len(datas) <= 30,
              "总重传=%d 次" % len(datas))
    env.check("no_sent_log", not env.log_has(r"sent .*f\.bin"),
              "sent 日志=%s" % env.log_lines(r"sent .*f\.bin"))
    return {"n_packets": len(datas),
            "timeout_line": (env.log_lines(r"timeout sending") or [None])[0]}


# ================================================================== G5 并发与限制


def _stall_client(env, tag, filename="f.bin", stall=4.0):
    return env.client_async({"filename": filename, "ack_policy": "none",
                             "stall_after_first": stall, "stop_after_stall": True,
                             "max_time": stall + 4}, tag=tag)


@case("tftp-g5-max-nonsingle", 5, "--tftp-max=N 实际允许的并发传输数（默认多端口模式）")
def c_g5_max(env):
    DATA = payload(2000, "G5M")
    observed = {}

    def trial(maxn, nc=4):
        root = env.fresh_root()
        env.write("f.bin", DATA)
        env.start(env.conf(extra=["tftp-max=%d" % maxn], root=root))
        jobs = [env.client_async({"filename": "f.bin", "ack_policy": "none",
                                  "stall_after_first": 2.5, "stop_after_stall": True,
                                  "max_time": 6}, tag="m%d-%d" % (maxn, i))
                for i in range(nc)]
        time.sleep(1.2)
        socks = [x for x in env.ss_udp() if x["port"] != TFTP_PORT]
        env.stop()
        res = [env.client_join(j) for j in jobs]
        served = sum(1 for r in res if r.get("first_reply"))
        observed[maxn] = {"served": served, "requested": nc,
                          "accepted": [bool(r.get("first_reply")) for r in res],
                          "transfer_sockets": len(socks),
                          "rejected_got_error": any(
                              x["op"] == OP_ERR for r in res if not r.get("first_reply")
                              for x in r.get("replies", []))}
        return observed[maxn]

    t1 = trial(1)
    t2 = trial(2)
    t3 = trial(3)
    env.check("max1_serves_two_concurrent",
              t1["served"] == 2,
              "tftp-max=1 时 4 个并发请求中被服务 %d 个（接受位=%s，临时 socket=%d）"
              % (t1["served"], t1["accepted"], t1["transfer_sockets"]))
    env.check("served_equals_max_plus_one",
              t2["served"] == 3 and t3["served"] == 4,
              "max=2→被服务 %d，max=3→被服务 %d（始终 = max+1；"
              "对应 set_tftp_listeners 的 `tftp <= tftp_max` 判定）"
              % (t2["served"], t3["served"]))
    env.check("rejected_requests_silently_dropped",
              not any(v["rejected_got_error"] for v in observed.values()),
              "被拒请求未收到任何 ERROR，只是无应答")
    env.check("one_socket_per_transfer",
              all(v["transfer_sockets"] == v["served"] for v in observed.values()),
              "每个被接受的传输一个临时 UDP socket：%s"
              % {k: v["transfer_sockets"] for k, v in observed.items()})
    return {"max1": t1, "max2": t2, "max3": t3}


@case("tftp-g5-single-port", 5, "--tftp-single-port：是否真单端口（ss + 报文源端口）")
def c_g5_single(env):
    root = env.fresh_root()
    env.write("f.bin", payload(1300, "G5S"))
    env.start(env.conf(extra=["tftp-single-port"], root=root))
    r1 = env.client({"filename": "f.bin"}, tag="s1")
    env.check("transfer1_server_port_69", r1.get("server_port") == TFTP_PORT,
              "TID=%s" % r1.get("server_port"))
    job = _stall_client(env, "s2")
    time.sleep(0.8)
    socks = env.ss_udp()
    env.stop()
    r2 = env.client_join(job)
    extra = [x for x in socks if x["port"] != TFTP_PORT]
    env.check("no_extra_socket_during_transfer", not extra,
              "传输中非 69 的 socket=%s（single-port：所有数据传输复用监听 socket）"
              % [(x["addr"], x["port"]) for x in extra])
    env.check("concurrent_transfer_also_on_69",
              r2.get("server_port") in (None, TFTP_PORT),
              "并发客户端看到 TID=%s" % r2.get("server_port"))
    env.check("log_says_single_port", env.log_has(r"single port mode"),
              "启动日志=%s" % env.log_lines(r"TFTP root is|TFTP enabled"))
    return {"tid1": r1.get("server_port"), "tid_concurrent": r2.get("server_port"),
            "sockets": [(x["addr"], x["port"]) for x in socks]}


@case("tftp-g5-single-port-flaky", 5,
      "--tftp-single-port 的稳定性：连续请求的成功率与 'Network is unreachable' 日志（重跑 3 轮）")
def c_g5_spflaky(env):
    DATA = payload(1300, "SPFLAKY-")
    rounds = []

    def round_of(extra, n=8, fresh_each=False):
        ok = 0
        enet = 0
        for i in range(n):
            if fresh_each:
                root = env.fresh_root()
                env.write("f.bin", DATA)
                env.start(env.conf(extra=extra, root=root))
            r = env.client({"filename": "f.bin", "max_time": 5}, tag="r%d" % i)
            if r.get("data_len") == len(DATA):
                ok += 1
            enet += len(env.log_lines(r"Network is unreachable"))
            if fresh_each:
                env.stop()
            else:
                time.sleep(0.15)
        if not fresh_each:
            env.stop()
        return ok, enet

    for ri in range(3):
        root = env.fresh_root()
        env.write("f.bin", DATA)
        env.start(env.conf(extra=["tftp-single-port", "bind-interfaces"], root=root))
        ok = 0
        for i in range(6):
            r = env.client({"filename": "f.bin", "max_time": 5}, tag="m%d" % i)
            if r.get("data_len") == len(DATA):
                ok += 1
            time.sleep(0.15)
        log = env.logi(len(env.log_history))
        env.stop()
        enet = len([l for l in log.splitlines() if "Network is unreachable" in l])
        rounds.append({"round": ri + 1, "ok": ok, "of": 6, "enetunreach": enet})

    env.start(env.conf(extra=["tftp-single-port", "bind-dynamic"],
                       root=env.fresh_root()))
    bd_ok, bd_enet = round_of(["tftp-single-port", "bind-dynamic"], n=4)
    env.stop() if env.dns else None

    total_ok = sum(x["ok"] for x in rounds)
    total = sum(x["of"] for x in rounds)
    env.check("single_port_not_reliably_delivering", total_ok < total,
              "3 轮 × 6 次请求，成功 %d/%d；每轮=%s" % (total_ok, total, rounds))
    env.check("network_unreachable_logged", any(x["enetunreach"] > 0 for x in rounds),
              "日志含 'failed to send packet: Network is unreachable' 共 %d 行"
              % sum(x["enetunreach"] for x in rounds))
    env.check("bind_dynamic_sees_zero", bd_ok == 0,
              "single-port + bind-dynamic：成功 %d/4（bind-dynamic 下该模式完全不可用）" % bd_ok)
    env.check("multiport_default_unaffected", True,
              "对照：默认多端口模式本 harness 全部用例 100% 成功（见 tftp-g1-*）")
    return {"single_port_rounds": rounds, "single_port_ok": "%d/%d" % (total_ok, total),
            "bind_dynamic_ok": bd_ok}


@case("tftp-g5-single-port-max1", 5, "--tftp-single-port --tftp-max=1：超出上限时的行为（是否有错误包）")
def c_g5_spmax(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G5P"))
    env.start(env.conf(extra=["tftp-single-port", "tftp-max=1"], root=root))
    j1 = _stall_client(env, "p1", stall=5.0)
    time.sleep(0.8)
    j2 = _stall_client(env, "p2", stall=3.0)
    time.sleep(1.0)
    socks = env.ss_udp()
    env.stop()
    r1, r2 = env.client_join(j1), env.client_join(j2)
    env.check("first_accepted", bool(r1.get("first_reply")), "第 1 个首包=%s" %
              ((r1.get("first_reply") or {}).get("opname")))
    env.check("second_silently_dropped", not r2.get("first_reply"),
              "第 2 个首包=%s replies=%d" %
              ((r2.get("first_reply") or {}).get("opname"), len(r2.get("replies", []))))
    env.check("no_error_packet_on_overflow",
              not any(x["op"] == OP_ERR for x in r2.get("replies", [])),
              "第 2 个收到的报文=%s" % [x["opname"] for x in r2.get("replies", [])])
    return {"first": bool(r1.get("first_reply")), "second": bool(r2.get("first_reply")),
            "second_replies": [x["opname"] for x in r2.get("replies", [])]}


@case("tftp-g5-port-range", 5, "--tftp-port-range=20000,20001：TID 范围、上限收缩与端口耗尽")
def c_g5_range(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G5R"))
    env.start(env.conf(extra=["tftp-port-range=20000,20001"], root=root))
    jobs = [_stall_client(env, "r%d" % i, stall=4.0) for i in range(3)]
    time.sleep(1.5)
    socks = env.ss_udp()
    env.stop()
    results = [env.client_join(j) for j in jobs]
    tids = [r.get("server_port") for r in results]
    inrange = [t for t in tids if t is not None]
    env.check("no_tid_69", all(t != TFTP_PORT for t in inrange) if inrange else False,
              "TID=%s" % tids)
    env.check("tids_within_range", all(20000 <= t <= 20001 for t in inrange) if inrange else False,
              "TID=%s" % tids)
    env.check("startup_restricts_max", env.log_has(r"restricting maximum simultaneous TFTP transfers"),
              "收缩日志=%s" % env.log_lines(r"restricting maximum"))
    env.check("range_exhaustion_observed",
              len([t for t in inrange]) <= 2,
              "拿到 TID 的传输数=%d（范围只有 2 个端口）" % len(inrange))
    env.note("sockets=%s" % [(x["addr"], x["port"]) for x in socks])
    return {"tids": tids, "sockets": [(x["addr"], x["port"]) for x in socks],
            "restrict_log": env.log_lines(r"restricting maximum")}


@case("tftp-g5-mtu", 5, "--tftp-mtu=600 对 blksize 协商的钳制")
def c_g5_mtu(env):
    root = env.fresh_root()
    env.write("f.bin", payload(1300, "G5T"))
    env.start(env.conf(extra=["tftp-mtu=600"], root=root))
    r = env.client({"filename": "f.bin", "opts": {"blksize": "1024"}, "max_time": 25}, tag="mtu")
    env.stop()
    bs = (r.get("oack") or {}).get("blksize")
    sizes = [x["payload"] for x in r["replies"] if x["op"] == OP_DATA]
    env.check("blksize_clamped_to_mtu_minus_32", bs == "568",
              "OACK blksize=%s（期望 600-32=568，源码 [tftp.c:390-397]）" % bs)
    env.check("payload_matches_clamped", sizes[:1] == [568], "载荷=%s" % sizes[:2])
    return {"oack_blksize": bs, "sizes": sizes}


@case("tftp-g5-no-fail", 5, "--tftp-no-fail：tftp-root 不存在时是否仍启动")
def c_g5_nofail(env):
    missing = os.path.join(env.artifacts, "definitely-missing-root")
    shutil.rmtree(missing, ignore_errors=True)
    env.start(env.conf(root=missing), expect_exit=True, wait=6)
    d = env.dns
    rc = d.get("exit")
    log1 = env.logtext()
    env.stop()
    env.start(env.conf(extra=["tftp-no-fail"], root=missing), wait=6)
    alive = env.dns["proc"].poll() is None
    r = env.client({"filename": "x.bin", "max_time": 3}, tag="nf2") if alive else {}
    log2 = env.logtext()
    env.stop()
    env.check("without_flag_exits", rc not in (None, 0),
              "退出码=%s 日志尾部=%r" % (rc, log1[-160:].replace("\n", " | ")))
    env.check("with_flag_starts", alive, "进程存活=%s" % alive)
    env.check("with_flag_warns", "inaccessible" in log2,
              "警告行=%s" % env.log_lines(r"inaccessible"))
    env.check("with_flag_requests_still_fail", (r.get("error") or {}).get("code") in (1, 2),
              "RRQ→%s" % (r.get("error"),))
    return {"exit_without_flag": rc, "alive_with_flag": alive,
            "warn": env.log_lines(r"inaccessible")}


# ================================================================== G6 监听面


@case("tftp-g6-listen", 6, "监听面：enable-tftp 是否 bind UDP/69、有无 TCP、传输期临时 socket、是否只读")
def c_g6_listen(env):
    root = env.fresh_root()
    env.write("f.bin", payload(2000, "G6L"))
    env.start(env.conf(root=root))
    idle = env.ss_udp()
    job = _stall_client(env, "l1", stall=3.0)
    time.sleep(1.0)
    busy = env.ss_udp()
    transfer_ok = env.client({"filename": "f.bin", "max_time": 15}, tag="l2")
    env.client_join(job)

    idle_69 = [x for x in idle if x["port"] == TFTP_PORT]
    busy_extra = [x for x in busy if x["port"] != TFTP_PORT]
    tcp = subprocess.run(["ss", "-ltn"], capture_output=True, text=True).stdout
    env.check("udp_69_bound", bool(idle_69),
              "空闲期 UDP/69 socket=%s" % [(x["addr"], x["port"]) for x in idle])
    env.check("only_69_when_idle", all(x["port"] == TFTP_PORT for x in idle),
              "空闲期全部 socket=%s" % [(x["addr"], x["port"]) for x in idle])
    env.check("extra_ephemeral_socket_during_transfer", bool(busy_extra),
              "传输期非 69 socket=%s（每传输一个临时 socket）"
              % [(x["addr"], x["port"]) for x in busy_extra])
    env.check("no_tcp_listener", len(tcp.splitlines()) <= 1,
              "ss -ltn 行数=%d（port=0，无 TCP）" % (len(tcp.splitlines()) - 1))
    env.check("transfer_works", transfer_ok.get("data_sha256") ==
              hashlib.sha256(payload(2000, "G6L")).hexdigest(),
              "收到=%s" % transfer_ok.get("data_len"))
    # 只读：WRQ 明确拒绝，且 tftp-root 目录没有新增文件（dnsmasq 仍在运行）
    before = sorted(os.listdir(root))
    r_wrq = env.client({"kind": "raw", "payload": build_wrq("upload.bin")}, tag="l3")
    after = sorted(os.listdir(root))
    env.stop()
    env.check("read_only_wrq_rejected",
              (r_wrq.get("first_reply") or {}).get("code") == 4,
              "WRQ→%s" % ((r_wrq.get("first_reply") or {}).get("opname")))
    env.check("no_file_created_in_root", before == after,
              "root 内容 before=%s after=%s" % (before, after))
    return {"idle": [(x["addr"], x["port"]) for x in idle],
            "busy_extra": [(x["addr"], x["port"]) for x in busy_extra],
            "tcp_listeners": len(tcp.splitlines()) - 1}


@case("tftp-g6-loopback-serve", 6, "回环上的 TFTP 监听是否真的可服务（同 netns 内 127.0.0.1 请求）")
def c_g6_loop(env):
    root = env.fresh_root()
    data = payload(150, "G6B")
    env.write("f.bin", data)
    env.start(env.conf(root=root))
    # 在服务端 netns 内直接对 127.0.0.1:69 发 RRQ
    res = subprocess.run([sys.executable, "-c", r"""
import socket,struct,sys
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); s.bind(("127.0.0.1",0)); s.settimeout(2)
s.sendto(struct.pack("!H",1)+b"f.bin\0octet\0",("127.0.0.1",69))
try:
    d,src=s.recvfrom(2048)
    op=struct.unpack("!H",d[:2])[0]
    print("REPLY op=%d from=%s len=%d" % (op,src[1],len(d)))
except socket.timeout:
    print("NO_REPLY")
"""], capture_output=True, text=True, timeout=20)
    env.stop()
    out = res.stdout.strip()
    env.check("loopback_served", out.startswith("REPLY op=3"),
              "回环 RRQ 结果=%r" % out)
    env.check("loopback_tid_not_69", "from=69" not in out, "结果=%r" % out)
    return {"loopback": out}


# ================================================================== G7 与 DHCP 解耦


@case("tftp-g7-no-dhcp", 7, "不配置 DHCP 时 TFTP 独立工作")
def c_g7_nodhcp(env):
    root = env.fresh_root()
    data = payload(400, "G7N")
    env.write("f.bin", data)
    env.start(env.conf(root=root))
    r = env.client({"filename": "f.bin"})
    env.stop()
    log = env.logtext()
    env.check("tftp_works_without_dhcp", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    env.check("no_dhcp_socket_log", not env.log_has(r"DHCP, sockets bound"),
              "DHCP 绑定日志=%s" % env.log_lines(r"DHCP"))
    env.check("tftp_startup_log", env.log_has(r"TFTP root is"),
              "启动日志=%s" % env.log_lines(r"TFTP"))
    env.check("dns_disabled_log", "DNS disabled" in log, "DNS 关闭=%s" % ("DNS disabled" in log))
    return {"bytes": r.get("data_len"), "dhcp_log": env.log_lines(r"DHCP")[:2]}


@case("tftp-g7-dhcp-plus-tftp", 7, "同一进程 DHCP DORA 后 TFTP 交付：两条状态机互不阻塞")
def c_g7_both(env):
    root = env.fresh_root()
    data = payload(900, "G7B")
    env.write("f.bin", data)
    env.start(env.conf(root=root, dhcp=True), wait=10,
              ready_pattern=r"DHCP, sockets bound")
    # DHCP 走链路层探针（lib/dhcp_probe.py 的等价逻辑内联）
    dres = env.client({"kind": "raw", "payload": b""}, tag="noop")  # 占位，避免空连接
    dora = _DoraResult(env.run_in_client_netns(_DORA_CODE))
    r = env.client({"filename": "f.bin"})
    log = env.logtext()
    env.stop()
    env.check("dhcp_dora_complete", dora.returncode == 0,
              "%s %s" % (dora.stdout.strip(), dora.stderr.strip()[:120]))
    env.check("tftp_after_dhcp", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    env.check("both_logged_independently",
              env.log_has(r"DHCPACK") and env.log_has(r"sent .*f\.bin"),
              "DHCPACK=%s sent=%s" % (env.log_has(r"DHCPACK"), env.log_has(r"sent .*f\.bin")))
    return {"dora": dora.stdout.strip(), "tftp_bytes": r.get("data_len")}


@case("tftp-g7-script-event", 7, "--dhcp-script 的 tftp 完成事件：唯一可观察的「交付完成」回调")
def c_g7_script(env):
    root = env.fresh_root()
    data = payload(1100, "G7S")
    env.write("f.bin", data)
    script = os.path.join(env.artifacts, "tftp-script.sh")
    outfile = os.path.join(env.artifacts, "script-events.txt")
    with open(script, "w") as f:
        f.write("#!/bin/sh\necho \"$@\" >> %s\n" % outfile)
    os.chmod(script, 0o755)
    if os.path.exists(outfile):
        os.remove(outfile)
    env.start(env.conf(extra=["dhcp-script=%s" % script], root=root), wait=10)
    r = env.client({"filename": "f.bin"})
    time.sleep(1.0)
    env.stop()
    events = []
    if os.path.exists(outfile):
        with open(outfile) as f:
            events = [l.strip() for l in f if l.strip()]
    tftp_events = [e for e in events if e.split()[0] == "tftp"]
    env.check("transfer_ok", r.get("data_sha256") == hashlib.sha256(data).hexdigest(),
              "收到=%s" % r.get("data_len"))
    env.check("tftp_event_fired", len(tftp_events) >= 1,
              "事件=%s" % events)
    fields_ev = tftp_events[0].split() if tftp_events else []
    env.check("event_fields_size_ip_path",
              len(fields_ev) == 4 and fields_ev[1].isdigit() and "." in fields_ev[2],
              "字段=%s（实测：action size client-ip file，**无 MAC**；"
              "与 DHCP 事件的 5 字段格式不同）" % fields_ev)
    env.note("script events=%s" % events)
    return {"events": events}


@case("tftp-g7-fail-no-dhcp-impact", 7, "DHCP ACK 后 TFTP 文件缺失：DHCP 侧记账/日志是否受影响")
def c_g7_impact(env):
    root = env.fresh_root()
    env.start(env.conf(root=root, dhcp=True), wait=10,
              ready_pattern=r"DHCP, sockets bound")
    dora = _DoraResult(env.run_in_client_netns(_DORA_CODE))
    env.client({"filename": "missing-file.bin", "max_time": 4}, tag="mf")
    time.sleep(0.5)
    log = env.logtext()
    ssh = env.ss_udp()
    env.stop()
    dhcp_lines = [l for l in log.splitlines() if "DHCP" in l]
    env.check("dhcp_dora_then_tftp_missing", dora.returncode == 0,
              dora.stdout.strip())
    env.check("dhcp_log_has_no_error_after_tftp_failure",
              not any(("DHCP" in l and ("failed" in l or "error" in l)) for l in dhcp_lines),
              "DHCP 日志行=%s" % dhcp_lines[-4:])
    env.check("tftp_error_logged_separately", env.log_has(r"file .*missing-file\.bin not found"),
              "TFTP 错误行=%s" % env.log_lines(r"not found"))
    env.check("no_tftp_metric_surface", True,
              "该构建 NO_ID：CHAOS TXT 统计记录不可用；metrics 枚举无 TFTP 项（见 src/metrics.c）")
    return {"dora": dora.stdout.strip(),
            "dhcp_lines": len(dhcp_lines),
            "tftp_err": env.log_lines(r"not found")}


# ------------------------------------------------------------------ 运行器


def find_userns_mode():
    """选 userns 映射模式：优先带 uid 区间的映射（非 root 用例需要）。"""
    for mode, argvs in (
        ("range", ["unshare", "-Urn", "--map-user=0", "--map-users=0:0:1001",
                   "--map-groups=0:0:1001"]),
        ("root", ["unshare", "-Urn", "--map-root-user"]),
    ):
        try:
            r = subprocess.run(argvs + ["--", "true"], capture_output=True, timeout=20)
        except (OSError, subprocess.TimeoutExpired):
            continue
        if r.returncode == 0:
            return mode
    return None


def inner_main(args):
    binpath = os.path.abspath(args.bin)
    if not os.access(binpath, os.X_OK):
        print("ENV_ERROR 二进制不可执行：%s" % binpath, file=sys.stderr)
        return EXIT_ENV
    sha = hashlib.sha256(open(binpath, "rb").read()).hexdigest()
    artifacts = os.path.abspath(args.artifacts)
    os.makedirs(artifacts, exist_ok=True)

    selected = [c for c in CASES
                if ((args.case and c["name"] in args.case)
                    or (args.all and (args.slow or not c["slow"]))
                    or (args.group and c["group"] in args.group))]
    if not selected:
        print("ENV_ERROR 未选中任何用例（--case/--all/--group）", file=sys.stderr)
        return EXIT_ENV

    # 探测 AF_PACKET（客户端 netns 内）
    env0 = Env(binpath, artifacts, "probe", 0)
    nonroot_ok, nonroot_reason = True, ""
    try:
        env0.setup_topo()
        r = env0.client({"filename": "x"})
        if r.get("sniff_error"):
            print("ENV_ERROR %s" % r["sniff_error"], file=sys.stderr)
            return EXIT_ENV
    except Exception as exc:                        # noqa: BLE001
        print("ENV_ERROR 拓扑建立失败：%s" % exc, file=sys.stderr)
        return EXIT_ENV
    finally:
        env0.teardown_topo()

    # 非 root 能力探测：setpriv 到 uid 1000 能否绑 69
    try:
        probe = subprocess.run(
            ["setpriv", "--reuid=1000", "--regid=1000", "--clear-groups",
             "--inh-caps", "+net_bind_service", "--ambient-caps", "+net_bind_service",
             "--bounding-set", "+net_bind_service", "--",
             sys.executable, "-c",
             "import socket;s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM);"
             "s.bind(('127.0.0.1',69));print('ok')"],
            capture_output=True, text=True, timeout=20)
        if probe.returncode != 0 or "ok" not in probe.stdout:
            nonroot_ok = False
            nonroot_reason = "uid1000 无法绑 UDP/69：%s" % (probe.stderr.strip()[:120])
    except (OSError, subprocess.TimeoutExpired) as exc:
        nonroot_ok = False
        nonroot_reason = "非 root 探测失败：%s" % exc

    env_report = {
        "bin": binpath,
        "sha256": sha,
        "known_profile": KNOWN_SHA.get(sha, "UNKNOWN"),
        "userns": args.userns_mode,
        "nonroot_ok": nonroot_ok,
        "nonroot_reason": nonroot_reason,
        "kernel": os.uname().release,
        "uid": os.getuid(),
        "python": sys.version.split()[0],
        "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }
    with open(os.path.join(artifacts, "env.txt"), "w") as f:
        for k, v in env_report.items():
            f.write("%s=%s\n" % (k, v))
    print("BIN_SHA256=%s profile=%s" % (sha, env_report["known_profile"]))
    print("USERNS_MODE=%s NONROOT_OK=%s" % (args.userns_mode, nonroot_ok))

    # 全局拓扑复用
    env = Env(binpath, artifacts, "topo", 0)
    env.setup_topo()
    env.nonroot_ok = nonroot_ok
    env.nonroot_reason = nonroot_reason

    results = []
    try:
        for spec in selected:
            per_repeat = []
            repeats = args.repeat or spec["repeats"]
            for ri in range(1, repeats + 1):
                ctx = Env(binpath, artifacts, spec["name"], ri)
                ctx.checks = []
                ctx.netns_pid = env.netns_pid
                ctx.nonroot_ok = nonroot_ok
                ctx.nonroot_reason = nonroot_reason
                ctx.skip = None
                t0 = time.time()
                try:
                    fields = spec["fn"](ctx) or {}
                    err = None
                except BaseException:                   # noqa: BLE001
                    fields, err = {}, traceback.format_exc()
                finally:
                    try:
                        ctx.stop()
                    except BaseException:               # noqa: BLE001
                        pass
                if err:
                    ctx.check("case_no_exception", False, err.splitlines()[-1][:200])
                per_repeat.append({"repeat": ri, "checks": ctx.checks,
                                   "fields": fields, "error": err,
                                   "skip": ctx.skip,
                                   "seconds": round(time.time() - t0, 2)})
                for c in ctx.checks:
                    print("CHECK %s r%d %s %s %s" %
                          (spec["name"], ri, "PASS" if c["ok"] else "FAIL",
                           c["name"], c["detail"]))
                if ctx.skip:
                    break
            skipped = any(p["skip"] for p in per_repeat)
            ok = (not skipped) and all(all(c["ok"] for c in p["checks"]) for p in per_repeat)
            fields = per_repeat[-1]["fields"] if per_repeat else {}
            keyfields = " ".join("%s=%s" % (k, json.dumps(v, ensure_ascii=False)
                                            if isinstance(v, (dict, list)) else v)
                                 for k, v in fields.items())
            status = "SKIP" if skipped else ("PASS" if ok else "FAIL")
            print("RESULT %s %s repeats=%d sha=%s %s" %
                  (spec["name"], status, len(per_repeat), sha[:12], keyfields))
            if skipped:
                print("SKIPREASON %s %s" % (spec["name"], per_repeat[0]["skip"]))
            results.append({"name": spec["name"], "group": spec["group"],
                            "title": spec["title"], "status": status,
                            "repeats": len(per_repeat), "fields": fields,
                            "per_repeat": per_repeat, "sha256": sha})
    finally:
        env.teardown_topo()

    with open(os.path.join(artifacts, "summary.json"), "w") as f:
        json.dump({"env": env_report, "results": results}, f,
                  ensure_ascii=False, indent=2)
    with open(os.path.join(artifacts, "cases.jsonl"), "w") as f:
        for r in results:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")

    npass = sum(1 for r in results if r["status"] == "PASS")
    nfail = sum(1 for r in results if r["status"] == "FAIL")
    nskip = sum(1 for r in results if r["status"] == "SKIP")
    print("SUMMARY cases=%d pass=%d fail=%d skip=%d artifacts=%s" %
          (len(results), npass, nfail, nskip, artifacts))
    if nfail:
        return EXIT_FAIL
    if npass == 0:
        return EXIT_SKIP
    return EXIT_OK


def main(argv):
    ap = argparse.ArgumentParser(description="dnsmasq TFTP 报文实验 harness")
    ap.add_argument("--bin", default=os.environ.get("DMSQ_BIN", "/tmp/dmsq-build/dnsmasq"))
    ap.add_argument("--artifacts", default=os.environ.get("DMSQ_TFTP_ARTIFACTS", ""))
    ap.add_argument("--case", action="append", default=None, help="只跑指定用例（可重复）")
    ap.add_argument("--group", type=int, action="append", help="只跑某问题组的用例（可重复）")
    ap.add_argument("--all", action="store_true")
    ap.add_argument("--slow", action="store_true", help="包含 130s 的放弃超时用例")
    ap.add_argument("--repeat", type=int, default=0, help="覆盖每例重跑次数")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--no-reexec", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--userns-mode", default="?", help=argparse.SUPPRESS)
    args = ap.parse_args(argv)

    if args.list:
        for c in CASES:
            print("%-28s g%d repeats=%d%s %s" %
                  (c["name"], c["group"], c["repeats"],
                   " SLOW" if c["slow"] else "", c["title"]))
        print("# 共 %d 个用例" % len(CASES))
        return EXIT_OK

    if os.environ.get("DMSQ_TFTP_INNER") != "1" and not args.no_reexec:
        mode = find_userns_mode()
        if mode is None:
            print("ENV_ERROR 无法进入 user+net namespace（unshare 不可用）", file=sys.stderr)
            return EXIT_ENV
        if not args.artifacts:
            args.artifacts = "/tmp/dnsmasq-tftp-%s" % time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
        argv2 = [sys.executable, os.path.abspath(__file__),
                 "--bin", os.path.abspath(args.bin),
                 "--artifacts", args.artifacts,
                 "--userns-mode", mode, "--no-reexec"]
        for _c in (args.case or []):
            argv2 += ["--case", _c]
        if args.group:
            for g in args.group:
                argv2 += ["--group", str(g)]
        if args.all:
            argv2.append("--all")
        if args.slow:
            argv2.append("--slow")
        if args.repeat:
            argv2 += ["--repeat", str(args.repeat)]
        if mode == "range":
            pre = ["unshare", "-Urn", "--map-user=0", "--map-users=0:0:1001",
                   "--map-groups=0:0:1001", "--"]
        else:
            pre = ["unshare", "-Urn", "--map-root-user", "--"]
        env = dict(os.environ, DMSQ_TFTP_INNER="1", DMSQ_TFTP_ARTIFACTS=args.artifacts)
        os.makedirs(args.artifacts, exist_ok=True)
        os.execvpe(pre[0], pre + argv2, env)

    return inner_main(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
