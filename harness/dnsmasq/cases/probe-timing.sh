#!/usr/bin/env bash
# harness/dnsmasq/cases/probe-timing.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/probe-timing.sh（实验记录期脚本）
# 迁移原因：原脚本 DM= 指向 .scratch/extra-src 的克隆二进制、产物写 /tmp/dmT，
#   且时延靠 `date` 打印起止时间戳由人眼比对。现改为 build-dnsmasq.sh 产物 + ${OUT}，
#   并把单次 DISCOVER→OFFER 时延直接量成毫秒（cases/probe-discover-latency.py）。
# 结论未改：测的是同一件事——ping 基线冲突探测是否给 DISCOVER 应答带来约 3 s 的时延，
#   配置除 `no-ping` 一行外完全相同（原记录 §5.5 的 A/B）。
#
# 测什么（两臂对照，每臂默认重复 3 次）：
#   default  配置不含 no-ping → 走 ICMP ping 基线冲突探测
#   no-ping  追加 no-ping    → 跳过探测
# 记录里的量级是 default ≈ 3.0 s、no-ping ≈ 0.0 s；本脚本把实测毫秒数打出来供核对。
#
# 用法：
#   ./probe-timing.sh                 # 两臂各 3 次
#   ./probe-timing.sh --runs 5
#   ./probe-timing.sh --arm default   # 只跑一臂（原脚本的行为）
#   DM/OUT 同 matrix.sh
#
# 证据边界：单 netns、单客户端、空池；时延量级只对这套环境成立（README.md §0）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"

RUNS=3
ARM=both
while [ $# -gt 0 ]; do
	case "$1" in
		--runs) RUNS="${2:?--runs 需要参数}"; shift 2 ;;
		--runs=*) RUNS="${1#*=}"; shift ;;
		--arm)  ARM="${2:?--arm 需要参数}"; shift 2 ;;
		--arm=*) ARM="${1#*=}"; shift ;;
		-h|--help) sed -n '1,30p' "$0"; exit 0 ;;
		*) dmsq_die "未知参数：$1" ;;
	esac
done

case_init_out probe-timing
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"

case_veth_pair "$SRV_IF" "$CLI_IF" "192.168.50.1/24" || dmsq_die "建 veth 失败"

# 用法：run_arm <arm 名> <conf 额外行> <mac>
# 每轮都重启实例并清空租约：同一 MAC 的第二个 DISCOVER 会命中已有租约而跳过 ping 探测，
# 那样量到的就不是空池时延（实测：不重启时同臂第 2、3 轮降到 0.3 ms）。原记录的 A/B
# 也是"同一客户端、同一空池"逐次重建，这里保持该前提。
run_arm() {
	local arm="$1" extra="$2" mac="$3"
	local conf="$W/$arm.conf" log="$W/$arm.dnsmasq.log"
	cat >"$conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h
dhcp-leasefile=$W/$arm.leases
log-dhcp
dhcp-boot=undionly.kpxe
$extra
CONF

	local i=1
	while [ "$i" -le "$RUNS" ]; do
		# 每轮：清空租约 + 新实例 ⇒ 空池。
		rm -f "$W/$arm.leases"
		: >"$log"
		local pid
		case_start_srv "$conf" "$log"
		pid=$CASE_SRV_PID
		case_wait_ready "$pid" "$log" 10

		printf 'ARM %s RUN %s ' "$arm" "$i"
		python3 "$CASE_DIR/probe-discover-latency.py" "$PROBE" "$CLI_IF" "$mac" 10 \
			>"$W/$arm-$i.txt" 2>&1
		grep -E 'LATENCY_MS|NO_REPLY|OFFER' "$W/$arm-$i.txt" | tr '\n' ' '
		echo
		case_stop_srv "$pid"
		i=$((i + 1))
	done
}

if [ "$ARM" = "both" ] || [ "$ARM" = "default" ]; then
	echo "=== arm: default (ping-based conflict detection active) ==="
	run_arm default "" 52:54:00:bb:00:01
fi

if [ "$ARM" = "both" ] || [ "$ARM" = "no-ping" ]; then
	echo "=== arm: no-ping ==="
	run_arm no-ping "no-ping" 52:54:00:bb:00:02
fi

echo "PROBE_TIMING_RESULT runs=$RUNS arm=$ARM out=$OUT"
