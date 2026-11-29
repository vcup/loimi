#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix2.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix2.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmM2。
#   克隆与 /tmp 临时目录不得作为证据来源，故改为 build-dnsmasq.sh 产物 + ${OUT}，
#   隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：G1–G3 与 H 的配置、客户端参数、判据原文照搬。
#
# 测什么：iPXE chainload 分流 + ProxyDHCP 与地址服务共存。
#   G  iPXE 分流键在 option 175（不是 option 77）
#   H  proxy 实例（无地址池）能否启动、对哪些客户端应答
#
# 用法：./matrix2.sh [--help 无]；DM/OUT 同 matrix.sh。
# 证据边界：合成报文，不是真实固件（README.md §0）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out matrix2
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"
SRV_ADDR="192.168.50.1/24"

case_veth_pair "$SRV_IF" "$CLI_IF" "$SRV_ADDR" || dmsq_die "建 veth 失败"

# 只保留启动相关字段；完整输出另存 $W/<tag>-probe-<n>.txt。
probe() {
	local tag="$1"
	shift
	python3 "$PROBE" --iface "$CLI_IF" "$@" --timeout 2.0 \
		>"$W/$tag.probe.txt" 2>&1
	grep -E "message-type|file \(BOOTP\)|siaddr|yiaddr|^ +6[67] |^ +93 |^ +175 |NO REPLY|ASSERT" \
		"$W/$tag.probe.txt"
}

echo "########## G: iPXE chainload branching (dhcp-match on option 175) ##########"
cat >"$W/g.conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h
dhcp-leasefile=$W/leases
no-ping
log-dhcp
dhcp-match=set:ipxe,175
dhcp-boot=tag:ipxe,http://192.168.50.1/boot.ipxe
dhcp-boot=undionly.kpxe
CONF
case_start_srv "$W/g.conf" "$W/dm-g.log"
P=$CASE_SRV_PID
case_wait_ready "$P" "$W/dm-g.log" 10

echo "--- G1: real iPXE (sends option 175) ---"
probe g1 --mac 52:54:00:02:00:01 --ipxe175 --request-options "1,3,6,67"
echo "--- G2: iPXE user-class only, NO option 175 (common misconfig trap) ---"
probe g2 --mac 52:54:00:02:00:02 --user-class "iPXE" --request-options "1,3,6,67"
echo "--- G3: plain legacy PXE (no 175) -> must get undionly.kpxe ---"
probe g3 --mac 52:54:00:02:00:03 --arch 0 --request-options "1,3,6,67"
case_stop_srv "$P"

echo
echo "########## H: ProxyDHCP + address server coexistence on one interface ##########"
echo "--- H: proxyDHCP only (no dhcp-range on this instance) ---"
cat >"$W/proxy.conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-leasefile=$W/leases
no-ping
log-dhcp
dhcp-boot=undionly.kpxe
pxe-service=x86PC,"Network Boot",undionly.kpxe
dhcp-range=192.168.50.0,proxy
CONF
case_start_srv "$W/proxy.conf" "$W/dm-proxy.log"
P=$CASE_SRV_PID
case_wait_ready "$P" "$W/dm-proxy.log" 10
kill -0 "$P" 2>/dev/null && echo "proxy dnsmasq ALIVE" || { echo "proxy DEAD"; cat "$W/dm-proxy.log"; }
probe h --mac 52:54:00:03:00:01 --arch 0 --request-options "1,3,6,67"
case_stop_srv "$P"
echo "--- proxy log ---"
grep -iE "proxy|PXE|no address|range" "$W/dm-proxy.log" | head -12 || true

echo "MATRIX2_RESULT cases=4 out=$OUT"
