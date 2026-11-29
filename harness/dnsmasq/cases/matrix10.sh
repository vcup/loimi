#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix10.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix10.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmM10，
#   且循环客户端以 heredoc 内嵌并硬编码 .scratch/dhcp-probe.py 的绝对路径。
#   现改为 build-dnsmasq.sh 产物 + ${OUT}，客户端拆到 probe-matrix10-loop.py。
# 结论未改：默认模式（两个实例绑同一接口 ⇒ 共用 server identifier）的拓扑、配置、
#   循环次数（20）与统计键名与原脚本逐项一致。
#
# 测什么：同一 L2 段上两个地址分配者。两种配置：
#   默认            两实例绑同一接口、该接口单地址 ⇒ server identifier 相同（原脚本行为）
#   --distinct-id   bridge + 两对 veth，每实例一个接口地址 ⇒ server identifier 可区分
#                  （能力版图 §3.9 的"实验 B"对照；该对照此前只是 /tmp 临时探针，
#                   现作为仓库用例提供，两条臂用同一个循环客户端与同一套统计）
#
# 用法：
#   ./matrix10.sh                      # 20 轮，共用 server-id
#   ./matrix10.sh --distinct-id        # 20 轮，可区分 server-id
#   ./matrix10.sh --runs 8 --distinct-id
#   DM=/path --out 略：DM/OUT 环境变量同 matrix.sh
#
# 证据边界：合成报文；20/20 与 8/8 都是配置决定的结果，不是概率（README.md §0）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

RUNS=20
DISTINCT_ID=0

# 先 re-exec 进 userns，再解析参数：否则 exec 时原始参数已丢失（参数解析会 shift 掉它们）。
case_reexec_in_userns "$0" "$@"

while [ $# -gt 0 ]; do
	case "$1" in
		--runs)        RUNS="${2:?--runs 需要参数}"; shift 2 ;;
		--runs=*)      RUNS="${1#*=}"; shift ;;
		--distinct-id) DISTINCT_ID=1; shift ;;
		-h|--help)     sed -n '1,30p' "$0"; exit 0 ;;
		*)             dmsq_die "未知参数：$1" ;;
	esac
done

case_init_out "matrix10"
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

if [ "$DISTINCT_ID" = "1" ]; then
	# 每个实例各绑一块 veth（各自一个接口地址），两端同挂一个 bridge；
	# 客户端在第三对上。这样 server_id() 取到的 context->local 不同。
	BR="br-dhcp"
	S1_IF="$SRV_IF"
	S2_IF="veth-s2"
	case_bridge3 "$BR" "$S1_IF" "$S2_IF" "$CLI_IF" "192.168.50.1/24" "192.168.50.2/24" ||
		dmsq_die "建 bridge 拓扑失败"
	echo "TOPOLOGY distinct-id: $S1_IF=192.168.50.1 $S2_IF=192.168.50.2 via $BR"
else
	case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"
	S1_IF="$SRV_IF"
	S2_IF="$SRV_IF"
	echo "TOPOLOGY shared-id: both instances on $SRV_IF (192.168.50.1)"
fi

cat >"$W/s1.conf" <<C1
port=0
interface=$S1_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.120,255.255.255.0,1h
dhcp-leasefile=$W/l1
no-ping
C1
cat >"$W/s2.conf" <<C2
port=0
interface=$S2_IF
bind-interfaces
dhcp-range=192.168.50.150,192.168.50.180,255.255.255.0,1h
dhcp-leasefile=$W/l2
no-ping
dhcp-boot=undionly.kpxe
C2

case_start_srv "$W/s1.conf" "$W/s1.log"

P1=$CASE_SRV_PID
case_start_srv "$W/s2.conf" "$W/s2.log"
P2=$CASE_SRV_PID
case_wait_ready "$P1" "$W/s1.log" 10
case_wait_ready "$P2" "$W/s2.log" 10

python3 "$CASE_DIR/probe-matrix10-loop.py" "$PROBE" "$CLI_IF" "$RUNS" \
	2>&1 | tee "$W/loop.txt"

case_stop_srv "$P1"
case_stop_srv "$P2"

# 把两侧实际使用的接口地址记下来，便于核对 server identifier 是否真的可区分。
{
	echo "topology=$([ "$DISTINCT_ID" = 1 ] && echo distinct-id || echo shared-id)"
	ip -4 -o addr show "$S1_IF" 2>/dev/null | awk '{print "s1_addr="$4}'
	ip -4 -o addr show "$S2_IF" 2>/dev/null | awk '{print "s2_addr="$4}'
} | tee "$W/topology.txt"

echo "MATRIX10_RESULT runs=$RUNS topology=$([ "$DISTINCT_ID" = 1 ] && echo distinct-id || echo shared-id) out=$OUT"
