#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix3.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix3.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmM3。
#   克隆与 /tmp 临时目录不得作为证据来源，故改为 build-dnsmasq.sh 产物 + ${OUT}，
#   隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：H1–H3 的配置、客户端参数、判据原文照搬。
#
# 测什么：纯 proxy 实例（dhcp-range=…,proxy，无地址池）对三类客户端的差异。
#   H1 PXE 客户端（option 60 PXEClient + arch 0）
#   H2 非 PXE 客户端（无 option 60）——不应拿到启动信息
#   H3 UEFI PXE 客户端 arch 6——proxy 重定向到端口 4011
#
# 用法：./matrix3.sh；DM/OUT 同 matrix.sh。
# 证据边界：合成报文，不是真实固件（README.md §0）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out matrix3
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"
SRV_ADDR="192.168.50.1/24"

case_veth_pair "$SRV_IF" "$CLI_IF" "$SRV_ADDR" || dmsq_die "建 veth 失败"

probe() {
	local tag="$1"
	shift
	python3 "$PROBE" --iface "$CLI_IF" "$@" --timeout 2.5 \
		>"$W/$tag.probe.txt" 2>&1
	grep -E "message-type|file \(BOOTP\)|sname|siaddr|yiaddr|^ +6[067] |^ +43 |^ +93 |^ +175 |NO REPLY" \
		"$W/$tag.probe.txt"
}

cat >"$W/proxy.conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-leasefile=$W/leases
no-ping
log-dhcp
dhcp-range=192.168.50.0,proxy
pxe-service=x86PC,"Network Boot",undionly.kpxe
CONF
case_start_srv "$W/proxy.conf" "$W/dm-proxy.log"
P=$CASE_SRV_PID
case_wait_ready "$P" "$W/dm-proxy.log" 10

echo "===== H1: PXE client with vendor class option 60 PXEClient, arch 0 ====="
probe h1 --mac 52:54:00:03:00:01 --arch 0 --vendor-class "PXEClient:Arch:00000:UNDI:002001" --request-options "1,3,6,43,60,67"
echo
echo "===== H2: NON-PXE client (no option 60) — must NOT get boot info ====="
probe h2 --mac 52:54:00:03:00:02 --request-options "1,3,6,67"
echo
echo "===== H3: UEFI PXE client, arch 6 (proxy redirects to port 4011) ====="
probe h3 --mac 52:54:00:03:00:03 --arch 6 --vendor-class "PXEClient:Arch:00006:UNDI:003000" --request-options "1,3,6,43,60,67"
case_stop_srv "$P"
echo
echo "===== proxy log ====="
cat "$W/dm-proxy.log"

echo "MATRIX3_RESULT cases=3 out=$OUT"
