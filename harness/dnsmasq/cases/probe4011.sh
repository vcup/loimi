#!/usr/bin/env bash
# harness/dnsmasq/cases/probe4011.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/probe4011.sh（实验记录期脚本）
#       与该记录期只在 /tmp 里跑过、未进仓库的 `/tmp/pxeonly4011.sh`（同目的：对比
#       "只配 dhcp-option-pxe" 与 "追加 pxe-service" 两种配置下的监听面）。
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dm4011；
#   对照臂依赖 /tmp 里的非仓库脚本，不能作为证据来源。现改为 build-dnsmasq.sh 产物 +
#   ${OUT}，两臂都在本脚本内，隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：只观察"proxy 实例实际 bind 了哪些 UDP socket"，不引入新判据。
#
# 测什么：4011 端口只在 enable_pxe 置位时才 bind（能力版图 §3.1 第 2 点）。
#   arm pxe-opt-only  只有 dhcp-option-pxe=encap:175,…  → 期望仅 <iface>:67
#   arm pxe-service   dhcp-range=…,proxy + pxe-service   → 期望 <iface>:67 与 <iface>:4011
#   两臂都用 `ss -ulnp` 看实际 socket，并打印启动日志相关行。
#
# 用法：./probe4011.sh [--arm pxe-opt-only|pxe-service|proxy|both]；DM/OUT 同 matrix.sh。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"

ARM=both
while [ $# -gt 0 ]; do
	case "$1" in
		--arm)   ARM="${2:?--arm 需要参数}"; shift 2 ;;
		--arm=*) ARM="${1#*=}"; shift ;;
		-h|--help) sed -n '1,28p' "$0"; exit 0 ;;
		*) dmsq_die "未知参数：$1" ;;
	esac
done

case_init_out probe4011
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"

# 用法：run_arm <arm 名> <配置正文>
# 起一个实例，打印它 bind 的 UDP socket 与启动日志里与 pxe/proxy/4011 有关的行。
run_arm() {
	local arm="$1" body="$2"
	local conf="$W/$arm.conf" log="$W/$arm.log"
	cat >"$conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-leasefile=$W/$arm.leases
no-ping
log-dhcp
$body
CONF

	local pid
	case_start_srv "$conf" "$log"
	pid=$CASE_SRV_PID
	case_wait_ready "$pid" "$log" 10

	echo "=== [$arm] sockets bound by dnsmasq ==="
	ss -ulnp 2>/dev/null | grep -i dnsmasq || echo "(ss 未列出 dnsmasq)"
	echo "=== [$arm] startup log (pxe|4011|proxy) ==="
	grep -iE "pxe|4011|proxy" "$log" || echo "(无匹配行)"
	echo
	case_stop_srv "$pid"
}

if [ "$ARM" = "both" ] || [ "$ARM" = "pxe-opt-only" ]; then
	# 臂 1：有地址池（:67 必 bind）+ 只配 dhcp-option-pxe，不配 pxe-service。
	run_arm pxe-opt-only 'dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h
dhcp-option-pxe=encap:175,190,"pxe-only-encap"'
fi

if [ "$ARM" = "both" ] || [ "$ARM" = "pxe-service" ]; then
	# 臂 2：与臂 1 同一份配置，只多一行 pxe-service —— 唯一变量。
	run_arm pxe-service 'dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h
dhcp-option-pxe=encap:175,190,"pxe-only-encap"
pxe-service=x86PC,"Network Boot",undionly.kpxe'
fi

if [ "$ARM" = "proxy" ]; then
	# 臂 3：原 probe4011.sh 的 proxy 配置（无地址池），用于 §3.8 的 4011 二次交换前提核对。
	run_arm proxy 'dhcp-range=192.168.50.0,proxy
pxe-service=x86PC,"Network Boot",undionly.kpxe'
fi

echo "PROBE4011_RESULT arm=$ARM out=$OUT"
