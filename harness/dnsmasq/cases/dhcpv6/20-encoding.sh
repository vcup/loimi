#!/usr/bin/env bash
# harness/dnsmasq/cases/dhcpv6/20-encoding.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/dhcpv6-experiment/20-encoding.sh
# 迁移原因：原脚本 DNSMASQ 默认指向 /tmp/vp/dnsmasq（克隆副本的产物），工作目录
#   /tmp/vp/v6，且要求调用者自己带 unshare 前缀。现改为 build-dnsmasq.sh 的
#   profile=minimal 树外构建产物 + ${OUT}，并自动进 userns。
# 结论未改：拓扑、地址、配置（59/60/61/62 的取值）、报文与打印格式全部照搬。
#
# 测什么：dnsmasq 为选项 59/60/61/62 生成的**字节级**编码。
#   记录 §4.2/§4.3 的观察：59 纯 ASCII、60 每串带 16-bit param-len、61 是 16-bit 列表、
#   62 固定 3 字节。
#
# 用法：./20-encoding.sh；DM/OUT 同 10-oro-matrix.sh。
#
# 证据边界：合成报文（docs/research/dnsmasq-dhcpv6-experiments.md §5）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"

# 被测二进制是 minimal profile（49008f26…）；默认值必须早于 source。
CASE_DEFAULT_PROFILE="minimal"
CASE_DEFAULT_BUILD_DIR="${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}"

# shellcheck source=../lib/case-net.sh
. "$CASE_DIR/../lib/case-net.sh"

[ -n "${DM:-}" ] || DM="$DMSQ_BUILD_DIR/dnsmasq"

case_reexec_in_userns "$0" "$@"
case_init_out v6-encoding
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

cat >"$W/e.conf" <<CONF
port=0
interface=v0
bind-dynamic
dhcp-leasefile=$W/e.leases
dhcp-range=::,constructor:v0,ra-stateless,64
enable-ra
dhcp-option=option6:61,00:07:00:00
dhcp-option=option6:62,00:01:01:08:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00
dhcp-option=option6:60,"alpha","beta two"
dhcp-option=option6:59,"http://[2001:db8:1::1]/a.efi"
log-dhcp
CONF

"$DM" --conf-file="$W/e.conf" --no-daemon --log-facility="$W/e.log" &
DPID=$!
dmsq_track_pid "$DPID"
sleep 1.5
kill -0 "$DPID" 2>/dev/null || { echo "dnsmasq died"; cat "$W/e.log" 2>/dev/null; exit 1; }

# 这段 python 与原文一致：绑 546、发往 ff02::1:2:547、打印 59/60/61/62 的 hex 与 option-len。
nsenter -t "$CPID" -n python3 - <<'PY' | tee "$W/encoding.txt"
import socket, struct
def opt(c, d): return struct.pack('!HH', c, len(d)) + d
body = opt(1, b'\x00\x03\x00\x01\x02\x00\x00\x00\x00\xbb') + opt(8, b'\x00\x00')
body += opt(6, b''.join(struct.pack('!H', c) for c in (59, 60, 61, 62)))
pkt = bytes([11]) + struct.pack('!I', 0x334455)[1:] + body
s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
s.bind(('::', 546)); s.settimeout(5)
s.sendto(pkt, ('ff02::1:2', 547, 0, 2))
d, a = s.recvfrom(8192)
print("=== ENCODING DETAIL ===")
i = 4
while i + 4 <= len(d):
    c, l = struct.unpack('!HH', d[i:i + 4]); v = d[i + 4:i + 4 + l]
    if c in (59, 60, 61, 62):
        label = {59: '59 bootfile-url', 60: '60 bootfile-param',
                 61: '61 client-arch', 62: '62 NII'}[c]
        print(f"  opt {label}: hex={v.hex(' ')}")
        print(f"       option-len={l} actual={len(v)}")
    i += 4 + l
PY

case_stop_srv "$DPID"
echo "V6_ENCODING_RESULT out=$OUT"
