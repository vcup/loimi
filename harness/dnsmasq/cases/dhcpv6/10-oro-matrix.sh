#!/usr/bin/env bash
# harness/dnsmasq/cases/dhcpv6/10-oro-matrix.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/dhcpv6-experiment/10-oro-matrix.sh
# 迁移原因：原脚本 DNSMASQ 默认指向 /tmp/vp/dnsmasq（由 00-setup 把只读 checkout 复制成
#   可变副本再编译的产物），工作目录 /tmp/vp/v6。那种副本不得作为证据来源，故改为：
#     - 被测二进制默认取 build-dnsmasq.sh 的 profile=minimal **树外**构建产物
#       ${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}/dnsmasq（= 记录中的 49008f26…c0b49）；
#     - 工作目录 W 落 ${OUT}/work，OUT 默认 /tmp/loimi-dnsmasq-cases/<ts>-v6-oro；
#     - 未在 userns 内时自动 unshare -Urn --map-root-user 重新执行（原脚本要求调用者
#       自己带 unshare 前缀）；
#     - 清理统一走 dmsq_cleanup（原脚本的 trap 只杀 netns 持有进程，未管 dnsmasq）。
# 结论未改：拓扑、地址、配置（ra-stateless、59/60/61/62、log-dhcp）、用例与判据全部照搬。
#
# 测什么：DHCPv6 ORO 判别——dnsmasq 是否只在客户端 ORO 请求时才发 RFC 5970 选项 59/60/61/62。
#   客户端由 11-oro-matrix.py 在子 netns 里手工构造 DHCPv6 报文（仅标准库）。
#
# 用法：
#   ./10-oro-matrix.sh
#   DM=/path/to/dnsmasq ./10-oro-matrix.sh
#   OUT=/tmp/my-v6 ./10-oro-matrix.sh
#
# 证据边界：合成报文，不是真实固件/dhcp6c（docs/research/dnsmasq-dhcpv6-experiments.md §5）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"

# 本族用例的被测二进制是 minimal profile（记录中的 49008f26…），不是 dhcpv4pxe。
# 这两个默认值必须在 source case-net.sh **之前**给出，否则 case-net.sh 会把
# CASE_PROFILE 定成 dhcpv4pxe，哈希校验就会拿错基准（而且 re-exec 会把错值传下去）。
CASE_DEFAULT_PROFILE="minimal"
CASE_DEFAULT_BUILD_DIR="${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}"

# shellcheck source=../lib/case-net.sh
. "$CASE_DIR/../lib/case-net.sh"

[ -n "${DM:-}" ] || DM="$DMSQ_BUILD_DIR/dnsmasq"

# 先 re-exec 进 userns（原脚本要求调用者自己带 unshare 前缀）。
case_reexec_in_userns "$0" "$@"

case_init_out v6-oro
case_resolve_dm
dmsq_install_cleanup_trap

# ------------------------------------------------------------------ 拓扑
# 服务端持有 2001:db8:1::1/64 于 v0；客户端在独立 netns 里，v1 搬进去后配 ::2。
# 必须加 ff02::/16 路由，否则客户端组播直接 ENETUNREACH（记录 §3 坑 1）。
ip link add v0 type veth peer name v1 || dmsq_die "建 veth 失败"
# 起一个真的持有新 netns 的后台进程（case_spawn_netns 会等到 ns inode 变化）。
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

cat >"$W/m.conf" <<CONF
port=0
interface=v0
bind-dynamic
dhcp-leasefile=$W/m.leases
dhcp-range=::,constructor:v0,ra-stateless,64
enable-ra
dhcp-option=option6:23,[2001:db8:1::1]
dhcp-option=option6:bootfile-url,"http://[2001:db8:1::1]/bootx64.efi"
dhcp-option=option6:bootfile-param,"a=1,b=2"
dhcp-option=option6:61,00:07
dhcp-option=option6:62,00:01:01
log-dhcp
CONF

# 日志用 --log-facility=<file>（原脚本写法，保留）：userns 内 dnsmasq 无法 chown 该文件，
# 会多一条 `warning: failed to change owner ... Invalid argument`。该 warning 不影响报文
# 结论，但会被下面那行 grep 筛出来——记录 §4.1 结尾的检查就是这样，本次未改判据。
"$DM" --conf-file="$W/m.conf" --no-daemon --log-facility="$W/m.log" &
DPID=$!
dmsq_track_pid "$DPID"
sleep 1.5
kill -0 "$DPID" 2>/dev/null || { echo "dnsmasq died"; cat "$W/m.log"; exit 1; }

nsenter -t "$CPID" -n python3 "$CASE_DIR/11-oro-matrix.py" | tee "$W/oro-matrix.txt"

echo
echo "=== dnsmasq log: config warnings (should be none besides log-owner) ==="
grep -iE 'warning|ignoring|duplicate|bad|error' "$W/m.log" | head -10 || true

case_stop_srv "$DPID"
echo "V6_ORO_RESULT out=$OUT"
