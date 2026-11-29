#!/usr/bin/env bash
# harness/dnsmasq/cases/probe4011b.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/probe4011b.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dm4011b。
#   克隆与 /tmp 临时目录不得作为证据来源，故改为 build-dnsmasq.sh 产物 + ${OUT}，
#   隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：**保留原脚本的前提与失败结果**——客户端 ciaddr 留 0.0.0.0、boot item 用 0,0。
#   在这两个前提下 dnsmasq 不应答（日志只到 `vendor class:` 一行）。
#   这不是 4011 的能力边界，而是探针前提不成立；三条真实前提见
#   docs/research/dnsmasq-dhcp-experiments.md §3.8 与 cases/probe4011-exchange.sh。
#
# 测什么：一次"照原样"的 4011 REQUEST，打印完整 dnsmasq 日志，用于展示失败形态。
#
# 用法：./probe4011b.sh；DM/OUT 同 matrix.sh。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out probe4011b
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"

cat >"$W/p.conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-leasefile=$W/leases
no-ping
log-dhcp
dhcp-range=192.168.50.0,proxy
pxe-service=x86PC,"Network Boot",undionly.kpxe
CONF

case_start_srv "$W/p.conf" "$W/p.log"

P=$CASE_SRV_PID
case_wait_ready "$P" "$W/p.log" 10

python3 "$PROBE" --iface "$CLI_IF" --mac 52:54:00:06:00:01 \
	--arch 0 --vendor-class "PXEClient:Arch:00000:UNDI:002001" \
	--request-options "1,3,6,43,60,67" --dst-port 4011 --src-port 4011 \
	--msg-type 3 --pxe-boot-item 0,0 --timeout 2.5 >"$W/probe.txt" 2>&1 || true
cat "$W/probe.txt"

echo "=== FULL dnsmasq log after 4011 REQUEST ==="
cat "$W/p.log"

case_stop_srv "$P"
echo "PROBE4011B_RESULT out=$OUT"
