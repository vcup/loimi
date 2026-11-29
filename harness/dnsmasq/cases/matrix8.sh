#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix8.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix8.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmM8。
#   克隆与 /tmp 临时目录不得作为证据来源，故改为 build-dnsmasq.sh 产物 + ${OUT}，
#   隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：拓扑（同一接口加 .1/.2 两个地址）、两个实例的配置、判据原文照搬。
#
# 测什么：一块网卡上两个竞争 DHCP server 的线级行为——用户"Landscape + dae/dnsmasq
#   共存且冲突未定位"场景的最小化模型。
#
# **已知无效对照**：本脚本给同一接口加 192.168.50.1 与 192.168.50.2，但两个实例都从
#   该接口取 server identifier，实测两个 OFFER 的 option 54 **都是** 192.168.50.1，
#   所以它**不是**"不同 server-id"的有效对照。要得到可区分的 server-id，用
#   matrix10.sh --distinct-id（bridge + 两对 veth，每实例一个接口地址）。
#   依据：docs/research/dnsmasq-dhcp-experiments.md §5.4、能力版图 §3.9。
#
# 用法：./matrix8.sh；DM/OUT 同 matrix.sh。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out matrix8
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"
ip addr add 192.168.50.2/24 dev "$SRV_IF"   # 第二个服务端身份（同一接口的第二个地址）

# server 1: 纯地址服务器，无启动信息
cat >"$W/s1.conf" <<C1
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.120,255.255.255.0,1h
dhcp-leasefile=$W/l1
no-ping
log-dhcp
C1
# server 2: 也是地址服务器（即冲突），外加启动信息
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

echo "=== both alive? ==="
kill -0 "$P1" 2>/dev/null && echo "s1 ALIVE" || echo "s1 DEAD"
kill -0 "$P2" 2>/dev/null && echo "s2 ALIVE" || echo "s2 DEAD"
echo
echo "=== ONE DISCOVER from a PXE client, 4s capture window ==="
python3 "$PROBE" --iface "$CLI_IF" \
	--mac 52:54:00:09:00:01 --arch 0 \
	--vendor-class "PXEClient:Arch:00000:UNDI:002001" \
	--request-options "1,3,6,67" --timeout 4.0 >"$W/probe.txt" 2>&1
head -40 "$W/probe.txt"
case_stop_srv "$P1"
case_stop_srv "$P2"

echo "MATRIX8_RESULT cases=1 out=$OUT"
