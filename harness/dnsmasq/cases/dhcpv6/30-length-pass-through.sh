#!/usr/bin/env bash
# harness/dnsmasq/cases/dhcpv6/30-length-pass-through.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/dhcpv6-experiment/30-length-pass-through.sh
# 迁移原因：原脚本 DNSMASQ 默认指向 /tmp/vp/dnsmasq（克隆副本的产物），工作目录
#   /tmp/vp/v6，且要求调用者自己带 unshare 前缀。现改为 build-dnsmasq.sh 的
#   profile=minimal 树外构建产物 + ${OUT}，并自动进 userns。
# 结论未改：**保留这个负面结果**——dnsmasq 对 option 61/62 不做长度校验，
#   配置为 1 字节也接受并原样发出（记录 §4.5）。
#
# 测什么：RFC 5970 §3.3 要求 option 61 的 option-len 为偶数且 > 0，§3.4 要求 option 62
#   恰为 3 字节。本用例配置 1 字节值，看服务器是否拦截。
#
# 用法：./30-length-pass-through.sh；DM/OUT 同 10-oro-matrix.sh。
#
# 证据边界：合成报文；只证明"这一份构建不拦截"，不是 RFC 合规判定
#   （docs/research/dnsmasq-dhcpv6-experiments.md §5）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"

# 被测二进制是 minimal profile（49008f26…）；默认值必须早于 source。
CASE_DEFAULT_PROFILE="minimal"
CASE_DEFAULT_BUILD_DIR="${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}"

# shellcheck source=../lib/case-net.sh
. "$CASE_DIR/../lib/case-net.sh"

[ -n "${DM:-}" ] || DM="$DMSQ_BUILD_DIR/dnsmasq"

case_reexec_in_userns "$0" "$@"
case_init_out v6-length
case_resolve_dm
dmsq_install_cleanup_trap

ip link add v0 type veth peer name v1 || dmsq_die "建 veth 失败"
case_spawn_netns
CPID=$CASE_NETNS_PID

ip link set v1 netns "$CPID" || dmsq_die "把 v1 移入子 netns 失败"
ip link set lo up
ip link set v0 up
ip -6 addr add 2001:db8:1::1/64 dev v0 nodad || dmsq_die "配置 v0 地址失败"
nsenter -t "$CPID" -n ip link set lo up
nsenter -t "$CPID" -n ip link set v1 up
nsenter -t "$CPID" -n ip -6 addr add 2001:db8:1::2/64 dev v1 nodad
nsenter -t "$CPID" -n ip -6 route add ff02::/16 dev v1

cat >"$W/b.conf" <<CONF
port=0
interface=v0
bind-dynamic
dhcp-leasefile=$W/b.leases
dhcp-range=::,constructor:v0,ra-stateless,64
enable-ra
dhcp-option=option6:61,00
dhcp-option=option6:62,01
log-dhcp
CONF

"$DM" --conf-file="$W/b.conf" --no-daemon --log-facility="$W/b.log" &
DPID=$!
dmsq_track_pid "$DPID"
sleep 1.5
kill -0 "$DPID" 2>/dev/null || { echo "dnsmasq died"; cat "$W/b.log" 2>/dev/null; exit 1; }

# 与原文一致：只请求 61/62，打印实际 option-len 与 hex，并对照 RFC 5970 的要求。
nsenter -t "$CPID" -n python3 - <<'PY' | tee "$W/length.txt"
import socket, struct
def opt(c, d): return struct.pack('!HH', c, len(d)) + d
body = opt(1, b'\x00\x03\x00\x01\x02\x00\x00\x00\x00\xcc') + opt(8, b'\x00\x00')
body += opt(6, struct.pack('!HH', 61, 62))
pkt = bytes([11]) + struct.pack('!I', 0x445566)[1:] + body
s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
s.bind(('::', 546)); s.settimeout(5)
s.sendto(pkt, ('ff02::1:2', 547, 0, 2))
d, a = s.recvfrom(8192)
print("=== MALFORMED-LENGTH WIRE RESULT ===")
i = 4
while i + 4 <= len(d):
    c, l = struct.unpack('!HH', d[i:i + 4]); v = d[i + 4:i + 4 + l]
    if c == 61:
        print(f"  opt 61: option-len={l} hex={v.hex(' ')}  "
              f"(RFC5970 3.3: MUST be even and > 0 -> len=1 is INVALID)")
    if c == 62:
        print(f"  opt 62: option-len={l} hex={v.hex(' ')}  "
              f"(RFC5970 3.4: option-len is exactly 3 -> len=1 is INVALID)")
    i += 4 + l
PY

case_stop_srv "$DPID"
echo "V6_LENGTH_RESULT out=$OUT"
