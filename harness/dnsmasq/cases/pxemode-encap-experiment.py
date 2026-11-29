#!/usr/bin/env python3
"""harness/dnsmasq/cases/pxemode-encap-experiment.py

来源：/home/vcup/projects/loimi/.scratch/pxemode-encap-experiment.py（实验记录期脚本）。
迁移原因：原脚本把探针与二进制硬编码为 `.scratch/dhcp-probe.py` 与
`.scratch/extra-src/dnsmasq/src/dnsmasq`（本地克隆），结果写死 /tmp/pxemode。
克隆与 /tmp 临时目录不得作为证据来源（harness/dnsmasq/README.md §0/§6），故改为：
  - DM      被测二进制，默认 build-dnsmasq.sh 的产物 ${DMSQ_BUILD_DIR:-/tmp/dmsq-build}/dnsmasq
  - PROBE   探针模块，默认同目录的 dhcp-probe.py
  - OUT     结果目录，默认 /tmp/loimi-dnsmasq-cases/<UTC 时间戳>-pxemode
  - 未在 userns 内时用 unshare -Urn --map-root-user 重新执行自身
用例表、判据与预期值均未改动。

Dedicated isolated experiment: research-note §3.6 `--dhcp-option-pxe` pxemode.

Tests the note's **U** (unresolved) item against real DHCPOFFER bytes:

    "For a NON-PXE client whose option 55 asks for the outer encapsulated option
     number (or which sends no option 55), does an
     `--dhcp-option-pxe=encap:<outer>,...` sub-option get emitted -- contrary to
     the man page wording 'only sent in reply to PXE clients'?"

Static model, all verified against /home/vcup/projects/dnsmasq @ cf08eee by
reading the fixed source before running (see EXPERIMENT NOTES at the bottom):

  A. `--dhcp-option-pxe` does NOT set `daemon->enable_pxe`. Only
     `--pxe-service` (option.c:4530) and `--pxe-prompt` (option.c:4455) do.
  B. `pxearch` is declared -1 (rfc2131.c:84) and assigned from option 93 only
     at rfc2131.c:961, which sits INSIDE the `if (enable_pxe && is_pxe_client())`
     block opened at rfc2131.c:880 (brace-depth analysis: depth 1 -> 3).
  C. Consequence: with `--dhcp-option-pxe` alone, `pxearch` stays -1 forever.
  D. `handle_encap` is called with `pxe_arch != 1` (rfc2131.c:2933).
     -1 != 1 -> pxemode 1 -> pxe_ok() ALLOWS pxe-only options.
  E. `option_filter` is called with `pxe_arch != -1` (rfc2131.c:2636).
     -1 != -1 -> false -> pxemode 0 -> pxe-only options SUPPRESSED.
  F. So encap path (D) and non-encap path (E) disagree for every client whose
     architecture is not positively known. For arch 1 (PC98) they also disagree,
     because `pxe_arch != 1` is false when pxe_arch really is 1.

Everything below is observed as real DHCPOFFER option bytes. Nothing here tests
Loimi: the Loimi tree has no program implementation.

Run:  ./pxemode-encap-experiment.py          # 自动进 userns
      DM=/path/to/dnsmasq OUT=/tmp/run ./pxemode-encap-experiment.py
退出码：0 全部与预期一致；1 出现 mismatch 或 error。
"""

import importlib.util
import os
import socket
import struct
import subprocess
import sys
import time

_CASE_DIR = os.path.dirname(os.path.abspath(__file__))

PROBE = os.environ.get("PROBE") or os.path.join(_CASE_DIR, "dhcp-probe.py")
DNSMASQ = os.environ.get("DM") or os.path.join(
    os.environ.get("DMSQ_BUILD_DIR", "/tmp/dmsq-build"), "dnsmasq")
IFACE = os.environ.get("CASE_CLI_IF", "veth-c")
SRV_IFACE = os.environ.get("CASE_SRV_IF", "veth-s")
SERVER_IP = "192.168.50.1"

_OUT = os.environ.get("OUT") or os.path.join(
    os.environ.get("CASE_ARTIFACT_ROOT", "/tmp/loimi-dnsmasq-cases"),
    time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + "-pxemode")
WORK = os.path.join(_OUT, "work")


def _build_if_missing():
    """DM 不存在时调用 harness 的 build-dnsmasq.sh（树外构建，不写源码树）。"""
    if os.path.exists(DNSMASQ):
        return
    harness = os.path.dirname(_CASE_DIR)
    profile = os.environ.get("CASE_PROFILE", "dhcpv4pxe")
    out_dir = os.environ.get("DMSQ_BUILD_DIR", "/tmp/dmsq-build")
    print(f"[setup] {DNSMASQ} 不存在，按 profile={profile} 现场构建", file=sys.stderr)
    r = subprocess.run([os.path.join(harness, "build-dnsmasq.sh"),
                        "--profile", profile, "--out", out_dir],
                       capture_output=True, text=True)
    if r.returncode != 0 or not os.path.exists(DNSMASQ):
        raise SystemExit(f"build-dnsmasq.sh 失败\n{r.stdout}\n{r.stderr}")


def _reexec_in_userns():
    """默认 netns 无 CAP_NET_ADMIN/CAP_NET_RAW；未在 userns 内时重新执行自身。

    必须用 execvpe 把 DMSQ_IN_USERNS=1 传下去。用 execvp 只继承 os.environ，
    子进程看不到哨兵变量，会再次 exec unshare —— 无限嵌套后 unshare 以
    "No space left on device"（嵌套 userns 上限）失败。
    """
    if os.environ.get("DMSQ_IN_USERNS") == "1":
        return
    env = dict(os.environ, DMSQ_IN_USERNS="1", DM=DNSMASQ, PROBE=PROBE, OUT=_OUT)
    os.execvpe("unshare", ["unshare", "-Urn", "--map-root-user", "--",
                           sys.executable, os.path.abspath(__file__)], env)


spec = importlib.util.spec_from_file_location("dp", PROBE)
dp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dp)

SENTINEL_ENCAP = 190
SENTINEL_ENCAP_VAL = b"pxe-only-encap"
SENTINEL_DIRECT = 193
SENTINEL_DIRECT_VAL = b"pxe-only-direct"

DEFAULT_55 = "1,3,6,67"
ARCH60 = {a: f"PXEClient:Arch:{a:05d}:UNDI:003000" for a in range(0, 10)}


def sh(cmd, check=True):
    r = subprocess.run(cmd, shell=True, capture_output=True, text=True)
    if check and r.returncode != 0:
        raise SystemExit(f"setup failed: {cmd}\n{r.stdout}\n{r.stderr}")
    return r


def setup_link():
    sh(f"ip link add {SRV_IFACE} type veth peer name {IFACE}")
    sh(f"ip link set {SRV_IFACE} up")
    sh(f"ip link set {IFACE} up")
    sh(f"ip addr add {SERVER_IP}/24 dev {SRV_IFACE}")


def parse_encap_subopts(payload):
    out, i = [], 0
    while i + 1 < len(payload):
        code = payload[i]
        ln = payload[i + 1]
        if code in (0, 255):
            i += 1
            continue
        out.append((code, payload[i + 2:i + 2 + ln]))
        i += 2 + ln
    return out


def observe(conf_body, *, send_arch, send_55, send_vendor=None, send_175=False,
            want_encap, mac_seed):
    """Start dnsmasq, send one DISCOVER, report whether the sentinel appeared.

    Returns ('PRESENT'|'ABSENT'|'ERROR', detail).
    """
    conf = f"{WORK}/case.conf"
    with open(conf, "w") as f:
        f.write("port=0\n"
                f"interface={SRV_IFACE}\n"
                "bind-interfaces\n"
                f"dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h\n"
                f"dhcp-leasefile={WORK}/leases\n"
                "no-ping\n"
                "log-dhcp\n")
        f.write(conf_body)

    log = f"{WORK}/case.log"
    proc = subprocess.Popen([DNSMASQ, "-d", "-C", conf, "--log-facility=-"],
                            stdout=open(log, "w"), stderr=subprocess.STDOUT)
    try:
        time.sleep(0.85)
        if proc.poll() is not None:
            return "ERROR", f"dnsmasq exited: {open(log).read()[-300:]}"

        mac = bytes.fromhex("52540c0000%02x" % (mac_seed % 256))
        xid = 0xC0DE0000 + mac_seed
        extras = []
        if send_55:
            extras.append((55, bytes(int(c) for c in send_55.split(","))))
        if send_arch is not None:
            extras.append((93, struct.pack("!H", send_arch)))
        if send_vendor:
            extras.append((60, send_vendor))
        if send_175:
            extras.append((175, b"\x01"))

        s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))
        s.bind((IFACE, 0))
        s.settimeout(0.15)
        s.send(dp.build_packet(xid, mac, 1, extras))

        offer, deadline = None, time.time() + 2.5
        while time.time() < deadline:
            try:
                raw, a = s.recvfrom(4096)
            except socket.timeout:
                continue
            if a[2] == socket.PACKET_OUTGOING:
                continue
            r = dp.parse_reply(raw)
            if r and r["xid"] == xid and \
                    dict(r["options"]).get(53, b"\xff")[0] == 2:
                offer = r
                break
        s.close()
        if offer is None:
            return "ERROR", "no OFFER captured"

        v175 = dict(offer["options"]).get(175)
        if want_encap:
            if v175 is None:
                return "ABSENT", "no option 175 in reply"
            for code, val in parse_encap_subopts(v175):
                if code == SENTINEL_ENCAP and val == SENTINEL_ENCAP_VAL:
                    return "PRESENT", f"opt175 sub{code}={val!r}"
            return "ABSENT", f"opt175 without sentinel sub{SENTINEL_ENCAP}"
        else:
            # non-encap form: option 193 carries the sentinel directly
            if v175 is not None:
                return "PRESENT", f"opt175 present (unexpected): {v175!r}"
            direct = dict(offer["options"]).get(SENTINEL_DIRECT)
            if direct == SENTINEL_DIRECT_VAL:
                return "PRESENT", f"opt{SENTINEL_DIRECT}={direct!r}"
            return "ABSENT", f"no opt{SENTINEL_DIRECT} in reply"
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()


ENCAP_CFG = f'dhcp-option-pxe=encap:175,{SENTINEL_ENCAP},"pxe-only-encap"\n'
DIRECT_CFG = f'dhcp-option-pxe={SENTINEL_DIRECT},"pxe-only-direct"\n'
PXE_SERVICE = 'pxe-service=x86PC,"Boot",undionly.kpxe\n'

# id, description, conf_body, client kwargs, want_encap, prediction
CASES = [
    # ---- Block 1: enable_pxe=0, i.e. `--dhcp-option-pxe` used on its own ----
    ("B1", "non-PXE, 55 asks outer 175  [encap pxe-opt]",
     ENCAP_CFG, dict(send_arch=None, send_55=DEFAULT_55 + ",175"), True,
     "PRESENT"),
    ("B2", "non-PXE, sends NO option 55  [encap pxe-opt]",
     ENCAP_CFG, dict(send_arch=None, send_55=None), True, "PRESENT"),
    ("B3", "non-PXE, 55 omits outer 175  [encap pxe-opt]",
     ENCAP_CFG, dict(send_arch=None, send_55=DEFAULT_55), True, "ABSENT"),
    ("B4", "PXE arch0+60, 55 asks 175   [encap pxe-opt]",
     ENCAP_CFG, dict(send_arch=0, send_55=DEFAULT_55 + ",175",
                     send_vendor=ARCH60[0]), True, "PRESENT"),
    ("B5", "PXE arch1+60, 55 asks 175   [encap pxe-opt]",
     ENCAP_CFG, dict(send_arch=1, send_55=DEFAULT_55 + ",175",
                     send_vendor=ARCH60[1]), True, "PRESENT"),
    ("B6", "non-PXE, 55 asks 193        [non-encap pxe-opt]",
     DIRECT_CFG, dict(send_arch=None, send_55=DEFAULT_55 + ",193"), False,
     "ABSENT"),
    ("B7", "PXE arch0+60, 55 asks 193    [non-encap pxe-opt]",
     DIRECT_CFG, dict(send_arch=0, send_55=DEFAULT_55 + ",193",
                      send_vendor=ARCH60[0]), False, "ABSENT"),
    ("B8", "tag mismatch (no opt175)     [encap pxe-opt]",
     "dhcp-match=set:ipxe,175\n"
     f'dhcp-option-pxe=tag:ipxe,encap:175,{SENTINEL_ENCAP},"pxe-only-encap"\n',
     dict(send_arch=None, send_55=DEFAULT_55 + ",175"), True, "ABSENT"),
    ("B9", "tag match (sends opt175)     [encap pxe-opt]",
     "dhcp-match=set:ipxe,175\n"
     f'dhcp-option-pxe=tag:ipxe,encap:175,{SENTINEL_ENCAP},"pxe-only-encap"\n',
     dict(send_arch=None, send_55=DEFAULT_55 + ",175", send_175=True), True,
     "PRESENT"),
    ("B10", "control: plain dhcp-option encap, non-PXE",
     f'dhcp-option=encap:175,{SENTINEL_ENCAP},"pxe-only-encap"\n',
     dict(send_arch=None, send_55=DEFAULT_55 + ",175"), True, "PRESENT"),

    # ---- Block 2: enable_pxe=1 (adding --pxe-service) ----
    ("C1", "non-PXE, 55 asks 175        [encap pxe-opt] +pxe-service",
     ENCAP_CFG + PXE_SERVICE,
     dict(send_arch=None, send_55=DEFAULT_55 + ",175"), True, "PRESENT"),
    ("C2", "PXE arch0+60, 55 asks 175   [encap pxe-opt] +pxe-service",
     ENCAP_CFG + PXE_SERVICE,
     dict(send_arch=0, send_55=DEFAULT_55 + ",175",
          send_vendor=ARCH60[0]), True, "PRESENT"),
    ("C3", "PXE arch1+60, 55 asks 175   [encap pxe-opt] +pxe-service",
     ENCAP_CFG + PXE_SERVICE,
     dict(send_arch=1, send_55=DEFAULT_55 + ",175",
          send_vendor=ARCH60[1]), True, "ABSENT"),
    ("C4", "PXE arch2+60, 55 asks 175   [encap pxe-opt] +pxe-service",
     ENCAP_CFG + PXE_SERVICE,
     dict(send_arch=2, send_55=DEFAULT_55 + ",175",
          send_vendor=ARCH60[2]), True, "PRESENT"),
    ("C5", "PXE arch0+60, 55 asks 193   [non-encap] +pxe-service",
     DIRECT_CFG + PXE_SERVICE,
     dict(send_arch=0, send_55=DEFAULT_55 + ",193",
          send_vendor=ARCH60[0]), False, "PRESENT"),
    ("C6", "non-PXE, 55 asks 193        [non-encap] +pxe-service",
     DIRECT_CFG + PXE_SERVICE,
     dict(send_arch=None, send_55=DEFAULT_55 + ",193"), False, "ABSENT"),
]


def main():
    _build_if_missing()
    _reexec_in_userns()

    # 说明：本脚本的 WORK 与结果目录在 userns 外已确定并通过 OUT/DM/PROBE 传入，
    # 因此重新 exec 后仍落在同一个 OUT，不会分到两个目录。
    sh(f"mkdir -p {WORK}")
    sh(f"rm -f {WORK}/leases", check=False)
    setup_link()

    sha = sh(f"sha256sum {DNSMASQ}").stdout.split()[0]
    size = os.path.getsize(DNSMASQ)
    ver = sh(f"{DNSMASQ} --version | head -1").stdout.strip()

    print("=" * 80)
    print("§3.6 --dhcp-option-pxe pxemode experiment (isolated userns, real packets)")
    print(f"binary : {DNSMASQ}")
    print(f"CASE_BINARY profile={os.environ.get('CASE_PROFILE', 'dhcpv4pxe')} "
          f"sha256={sha} bytes={size}")
    print(f"CASE_VERSION {ver}")
    print(f"CASE_OUT {_OUT}")
    print(f"link   : server {SERVER_IP} on {SRV_IFACE} <-> client on {IFACE}")
    print("=" * 80)
    print()

    rows, mismatch = [], 0
    for i, (cid, desc, conf, kw, want_encap, pred) in enumerate(CASES):
        verdict, detail = observe(conf, want_encap=want_encap, mac_seed=i + 1,
                                  **kw)
        ok = (verdict == pred)
        mismatch += (not ok)
        rows.append((cid, desc, pred, verdict, ok))
        print(f"[{cid:3s}] {'PASS' if ok else 'MISMATCH'}  "
              f"pred={pred:7s} obs={verdict:7s}  {desc}")
        print(f"        {detail}")

    print()
    print("-" * 80)
    print(f"{'id':4s} {'predicted':10s} {'observed':10s} {'agrees':7s} description")
    for cid, desc, pred, obs, ok in rows:
        print(f"{cid:4s} {pred:10s} {obs:10s} {str(ok):7s} {desc}")
    print("-" * 80)
    errs = [r for r in rows if r[3] == "ERROR"]
    print(f"cases={len(rows)}  mismatches={mismatch}  errors={len(errs)}")
    return 0 if mismatch == 0 and not errs else 1


if __name__ == "__main__":
    sys.exit(main())
