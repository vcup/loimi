#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix9.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix9.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmM9，
#   且客户端逻辑以 heredoc 内嵌并硬编码 .scratch/dhcp-probe.py 的绝对路径。
#   现改为 build-dnsmasq.sh 产物 + ${OUT}，客户端拆到 probe-matrix9-client.py。
# 结论未改：拓扑、两个实例配置、请求参数与输出格式均与原脚本一致。
#
# 测什么：同一接口、两个 DHCP server 共用 server identifier 时，客户端 REQUEST 会得到什么
#   回应——即 RFC 2131 §4.3 的歧义（原记录 §5.4 的单次过程）。
#   注意本脚本的"共用 server-id"来自两个实例绑同一接口、该接口只有 192.168.50.1。
#
# 用法：./matrix9.sh；DM/OUT 同 matrix.sh。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out matrix9
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"

cat >"$W/s1.conf" <<C1
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.120,255.255.255.0,1h
dhcp-leasefile=$W/l1
no-ping
log-dhcp
C1
cat >"$W/s2.conf" <<C2
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.150,192.168.50.180,255.255.255.0,1h
dhcp-leasefile=$W/l2
no-ping
log-dhcp
dhcp-boot=undionly.kpxe
C2

case_start_srv "$W/s1.conf" "$W/s1.log"

P1=$CASE_SRV_PID
case_start_srv "$W/s2.conf" "$W/s2.log"
P2=$CASE_SRV_PID
case_wait_ready "$P1" "$W/s1.log" 10
case_wait_ready "$P2" "$W/s2.log" 10

python3 "$CASE_DIR/probe-matrix9-client.py" "$PROBE" "$CLI_IF" \
	>"$W/client.txt" 2>&1
cat "$W/client.txt"

case_stop_srv "$P1"
case_stop_srv "$P2"

echo
echo "=== s1 log ==="; grep -iE "DHCP|reply" "$W/s1.log" | tail -8 || true
echo "=== s2 log ==="; grep -iE "DHCP|reply" "$W/s2.log" | tail -8 || true

echo "MATRIX9_RESULT cases=1 out=$OUT"
