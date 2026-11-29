#!/usr/bin/env bash
# cases/relay-delayed-reply.sh
#
# 用例：当 DHCP server 的应答被延后（--dhcp-reply-delay 或默认的冲突探测 ping 等待）时，
#       relay 对**第一条**应答的转发行为。
#
# 背景：这是本次实验意外发现的、可复现的时序相关行为。默认（无 --no-ping）时
# dnsmasq 作 server 会先 ping 候选地址约 3s（PING_WAIT）再发 OFFER；用
# --dhcp-reply-delay 可以把这个延后变成确定值。测试矩阵：
#
#   拓扑：client / relay / server 三 netns（同 relay-giaddr.sh）
#   D0  server 无延迟                         → 第 1 个客户端应成功
#   D1  server --dhcp-reply-delay=1           → 观察
#   D2  server --dhcp-reply-delay=2           → 观察
#   D3  server 无延迟，第 2/3 个客户端（同一 relay 进程）→ 应成功（对照）
#   D4  server --dhcp-reply-delay=2，第 1 个客户端失败后第 2/3 个 → 观察是否恢复
#
# 判据只记录"客户端单发 DISCOVER 是否拿到 OFFER/ACK"以及 relay 的转发日志条数。
# 该用例**不**断言"应当如何"，只把可复现事实固定下来（结论标 W，机制标 U）。
set -eu

SELF_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=relay-lib-case.sh
. "$SELF_DIR/relay-lib-case.sh"
# shellcheck source=relay-lib-topo.sh
. "$SELF_DIR/relay-lib-topo.sh"

PROBE="$SELF_DIR/relay-lib-frame.py"
case_parse_args "$@"
case_setup
case_reexec
case_env_ok
case_begin
topo_install_trap

getf() {
	printf '%s' "$1" | python3 -c '
import json,sys
line=sys.stdin.read().strip()
if not line: print("-"); raise SystemExit
try: d=json.loads(line)
except Exception: print("-"); raise SystemExit
v=d.get(sys.argv[1],"-")
if isinstance(v,list): v=",".join(map(str,v))
print(v)' "$2" 2>/dev/null || echo "-"
}
grepf() { grep -- "$2" "$1" 2>/dev/null | head -1 || true; }

build3() {
	topo_spawn_netns cli
	topo_spawn_netns relay
	topo_spawn_netns srv
	topo_veth cli ceth0 relay rcli0
	topo_veth relay rsrv0 srv seth0
	topo_lo cli; topo_lo relay; topo_lo srv
	topo_ip relay 10.74.1.1/24 rcli0
	topo_ip relay 10.74.2.1/24 rsrv0
	topo_ip srv 10.74.2.2/24 seth0
	topo_up relay rcli0; topo_up relay rsrv0; topo_up srv seth0; topo_up cli ceth0
	topo_route srv 10.74.1.0/24 10.74.2.1
}

# 一组完整生命周期：<workdir> <delay 秒，0=不加> <客户端个数>
# 客户端逐个、单发（--retrans 0），每个 mac 不同。
scenario() {
	local D="$1" delay="$2" n="$3"
	mkdir -p "$D"
	{
		echo "port=0"
		echo "no-resolv"
		echo "no-hosts"
		echo "interface=seth0"
		echo "bind-interfaces"
		echo "dhcp-range=10.74.1.50,10.74.1.99,255.255.255.0,1h"
		echo "dhcp-leasefile=$D/s.leases"
		echo "no-ping"
		echo "log-dhcp"
		[ "$delay" != "0" ] && echo "dhcp-reply-delay=$delay"
	} >"$D/s.conf"
	cat >"$D/r.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.74.1.1,10.74.2.2
dhcp-leasefile=$D/r.leases
log-dhcp
EOF
	: >"$D/s.leases"
	local sp rp
	sp="$(topo_dnsmasq srv "$CASE_BIN" "$D/s.conf" "$D/s.log")"
	topo_wait_log "$D/s.log" 'sockets bound' 20 || true
	rp="$(topo_dnsmasq relay "$CASE_BIN" "$D/r.conf" "$D/r.log")"
	topo_wait_log "$D/r.log" 'relay from' 20 || true
	local i=1
	while [ "$i" -le "$n" ]; do
		topo_run cli python3 "$PROBE" client --iface ceth0 \
			--mac "02:00:00:74:01:0$i" --mode dora --secs 10 --retrans 0 \
			--out "$D/c$i.jsonl" >"$D/c$i.result" 2>&1 || true
		sleep 0.3
		i=$((i + 1))
	done
	topo_stop_pid "$rp"; topo_stop_pid "$sp"
}

result_of() { grepf "$1/c$2.jsonl" '"msg": "ACK"' | grep -q . && echo ACK || echo NONE; }

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"

	# ---------------- D0：无延迟（基线）
	build3
	scenario "$W/d0" 0 1
	R0="$(result_of "$W/d0" 1)"
	F0="$(grep -c 'DHCP relay at' "$W/d0/r.log" || true)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------- D1：delay=1
	build3
	scenario "$W/d1" 1 1
	R1="$(result_of "$W/d1" 1)"
	F1="$(grep -c 'DHCP relay at' "$W/d1/r.log" || true)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------- D2：delay=2
	build3
	scenario "$W/d2" 2 1
	R2="$(result_of "$W/d2" 1)"
	F2="$(grep -c 'DHCP relay at' "$W/d2/r.log" || true)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------- D3：无延迟，三个客户端（对照：同一 relay 进程反复可用）
	build3
	scenario "$W/d3" 0 3
	D3A="$(result_of "$W/d3" 1)"; D3B="$(result_of "$W/d3" 2)"; D3C="$(result_of "$W/d3" 3)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------- D4：delay=2，三个客户端（观察是否只有第 1 个受影响）
	build3
	scenario "$W/d4" 2 3
	D4A="$(result_of "$W/d4" 1)"; D4B="$(result_of "$W/d4" 2)"; D4C="$(result_of "$W/d4" 3)"
	D4F="$(grep -c 'DHCP relay at' "$W/d4/r.log" || true)"
	# server 侧是否发出了 OFFER（区分"server 没应答"与"relay 没转发"）
	D4_SRV_OFFER="$(grep -c 'DHCPOFFER' "$W/d4/s.log" || true)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	case_obs "run=$CASE_RUN" "phase=single_client" \
		"delay0_ack=$R0" "delay0_relay_forwards=$F0" \
		"delay1_ack=$R1" "delay1_relay_forwards=$F1" \
		"delay2_ack=$R2" "delay2_relay_forwards=$F2"
	case_obs "run=$CASE_RUN" "phase=multi_client" \
		"nodly=$(printf '%s/%s/%s' "$D3A" "$D3B" "$D3C")" \
		"delay2=$(printf '%s/%s/%s' "$D4A" "$D4B" "$D4C")" \
		"delay2_relay_forwards=$D4F" "delay2_server_offers=$D4_SRV_OFFER"

	# 基线：无延迟时单发必须成功
	case_check "r$CASE_RUN.D0_no_delay_single_ok" "ACK" "$R0"
	# 对照：同一 relay 进程连续服务多个客户端（无延迟）全部成功
	case_check "r$CASE_RUN.D3_multi_no_delay_all_ok" "ACK/ACK/ACK" \
		"$(printf '%s/%s/%s' "$D3A" "$D3B" "$D3C")"
	# 关键实测：延迟 ≥2s 时第一条单发应答稳定不到客户端；server 确实发了 OFFER。
	# delay=1s 落在边界上（3 次重跑里 1 次 ACK、2 次 NONE），因此只记录取值、
	# 不断言方向——它证明的是"存在一个 1~2 秒量级的阈值"，而不是一个确定值。
	case_check_in "r$CASE_RUN.D1_delay1_boundary" "ACK,NONE" "$R1"
	case_check "r$CASE_RUN.D2_delay2_first_client_no_ack" "NONE" "$R2"
	case_check "r$CASE_RUN.D4_delay2_first_of_three_fails" "NONE" "$D4A"
	# 且后续客户端恢复（说明不是 relay 整体坏了，而是首条时序相关）
	case_check "r$CASE_RUN.D4_second_recovers" "ACK" "$D4B"
	case_check "r$CASE_RUN.D4_third_ok" "ACK" "$D4C"
	# server 侧每次都应发出 OFFER（共 3 个客户端 × 1 次）
	case_check "r$CASE_RUN.D4_server_emitted_all_offers" "3" "$D4_SRV_OFFER"
done

case_end
