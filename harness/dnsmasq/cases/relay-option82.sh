#!/usr/bin/env bash
# cases/relay-option82.sh
#
# 用例：option 82（RFC 3046 relay agent info）在 relay 路径上的逐个可观察事实，
#       以及 --dhcp-circuitid / --dhcp-remoteid 的 tag 匹配效果。
#
# 拓扑：client / relay / server 三个 netns。
#
#   [client] ceth0 == rcli0 10.71.1.1/24 [relay] rsrv0 10.71.2.1/24 == seth0 10.71.2.2/24 [server]
#
# O1  普通 relay（--dhcp-relay）不自行注入 option 82：relay→server 帧里没有 82
# O2  客户端自带 option 82 → 普通 relay 原样透传给 server（不改写、不追加）
# O3  server 把收到的 82 原样回显（rfc2131.c:189-205 把 agent-id 移到末尾再回填）
# O4  普通 relay 回传给客户端时不剥离 82（与 split-relay 不同；split 在 relay_reply4 里剥）
# O5  --dhcp-circuitid 按 82 子选项 1 的精确字节匹配 → 打 tag → 该 tag 的 option 生效
# O6  --dhcp-remoteid 按 82 子选项 2 精确匹配 → 打 tag
# O7  circuit-id 字节不匹配时不打 tag（负例）
# O8  giaddr=0 且带 82 的入包：dnsmasq 作为 server 仍应答（不按 RFC 3046 §2.1 丢弃），
#     记录该行为；不作为合规判定
# O9  --dhcp-proxy：server-id 是否被改写为 relay 地址（CONTEXT_PROXY 语义的前置）
# O10 回包 ingress 过滤：--dhcp-relay 的第三参数指定 server-facing 接口，
#     回包从别的接口到达时是否被丢弃
#
# 证据边界：全部是合成报文 + 隔离 netns。不判定 RFC 3046 合规性。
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
if isinstance(v,dict): v=json.dumps(v,sort_keys=True)
print(v)' "$2" 2>/dev/null || echo "-"
}
grepf() { grep -- "$2" "$1" 2>/dev/null | head -1 || true; }

# 建三 netns 拓扑。参数：<client 地址/前缀或空> <relay cli 侧> <relay srv 侧> <server 侧>
build3() {
	topo_spawn_netns cli
	topo_spawn_netns relay
	topo_spawn_netns srv
	topo_veth cli ceth0 relay rcli0
	topo_veth relay rsrv0 srv seth0
	topo_lo cli; topo_lo relay; topo_lo srv
	topo_ip relay "$1" rcli0
	topo_ip relay "$2" rsrv0
	topo_ip srv "$3" seth0
	topo_up relay rcli0; topo_up relay rsrv0; topo_up srv seth0; topo_up cli ceth0
	topo_route srv "${1%/*}" "${2%%/*}"
}

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"

	# ------------------------------------------------- O1..O4 普通 relay 的 82 透传
	build3 10.71.1.1/24 10.71.2.1/24 10.71.2.2/24
	cat >"$W/s1.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.71.1.50,10.71.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s1.leases
no-ping
log-dhcp
EOF
	cat >"$W/r1.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.71.1.1,10.71.2.2
dhcp-leasefile=$W/r1.leases
log-dhcp
EOF
	topo_run srv python3 "$PROBE" sniff --iface seth0 --secs 14 --out "$W/sn-srv1.jsonl" >/dev/null 2>&1 & SN=$!
	sleep 0.5
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s1.conf" "$W/s1.log")"
	topo_wait_log "$W/s1.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r1.conf" "$W/r1.log")"
	topo_wait_log "$W/r1.log" 'relay' 20 || true
	# O1：客户端不带 82
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:01 \
		--mode dora --hostname no82 --secs 6 --out "$W/o1.jsonl" >"$W/o1.result" 2>&1 || true
	sleep 0.3
	# O2：客户端自带 82（circuit-id=aa:bb:cc:dd）
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:02 \
		--mode dora --hostname with82 --opt82 0104aabbccdd \
		--secs 6 --out "$W/o2.jsonl" >"$W/o2.result" 2>&1 || true
	sleep 0.8
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	wait "$SN" 2>/dev/null || true

	# 从 server 侧抓包里按 chaddr 分拣
	srvframes() { grep -- "\"chaddr\": \"$1\"" "$W/sn-srv1.jsonl" 2>/dev/null || true; }
	O1_D="$(srvframes 02:00:00:71:00:01 | grep -m1 '"msg": "DISCOVER"')"
	O2_D="$(srvframes 02:00:00:71:00:02 | grep -m1 '"msg": "DISCOVER"')"
	O2_O="$(srvframes 02:00:00:71:00:02 | grep -m1 '"msg": "OFFER"')"
	O1_C_OFFER="$(grepf "$W/o1.jsonl" '"msg": "OFFER"')"
	O2_C_ACK="$(grepf "$W/o2.jsonl" '"msg": "ACK"')"

	case_obs "run=$CASE_RUN" "phase=relay_82" \
		"O1_relay_to_server_opt82=$(getf "$O1_D" opt82_hex)" \
		"O2_relay_to_server_opt82=$(getf "$O2_D" opt82_hex)" \
		"O2_server_offer_opt82=$(getf "$O2_O" opt82_hex)" \
		"O2_client_ack_opt82=$(getf "$O2_C_ACK" opt82_hex)" \
		"O1_client_offer_opt82=$(getf "$O1_C_OFFER" opt82_hex)"

	case_check "r$CASE_RUN.O1_no_82_injected_by_plain_relay" "-" "$(getf "$O1_D" opt82_hex)"
	case_check "r$CASE_RUN.O2_client_82_passed_through" "01:04:aa:bb:cc:dd" "$(getf "$O2_D" opt82_hex)"
	case_check "r$CASE_RUN.O3_server_echoes_82" "01:04:aa:bb:cc:dd" "$(getf "$O2_O" opt82_hex)"
	# 普通 relay（非 split）不剥离 82：客户端仍能看到
	case_check "r$CASE_RUN.O4_plain_relay_does_not_strip_82" "01:04:aa:bb:cc:dd" "$(getf "$O2_C_ACK" opt82_hex)"
	case_check "r$CASE_RUN.O1_client_gets_lease" "ACK" "$(getf "$(grepf "$W/o1.jsonl" '"msg": "ACK"')" msg)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ------------------------------------------------- O5..O7 circuitid / remoteid tag
	build3 10.71.1.1/24 10.71.2.1/24 10.71.2.2/24
	# 每一步都用全新的 server+relay 生命周期。
	# 理由：实测发现同一条 relay 进程连续处理多个客户端时，转发会间歇性中断
	# （见报告"未闭合项 R-01"）；每个子项独立起停可让结论只依赖单次交互，
	# 互不污染，也不把该间歇性写成断言。
	o567() {
		local tag="$1" mac="$2" opt82="$3"
		local D="$W/$tag.d"
		mkdir -p "$D"
		cat >"$D/s.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.71.1.50,10.71.1.99,255.255.255.0,1h
dhcp-leasefile=$D/s.leases
no-ping
log-dhcp
dhcp-circuitid=set:circ,aa:bb:cc:dd
dhcp-remoteid=set:rem,00:00:00:2a
dhcp-option=tag:circ,option:domain-name,"from-circuit"
dhcp-option=tag:rem,option:domain-name,"from-remote"
EOF
		cat >"$D/r.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.71.1.1,10.71.2.2
dhcp-leasefile=$D/r.leases
log-dhcp
EOF
		local sp rp
		sp="$(topo_dnsmasq srv "$CASE_BIN" "$D/s.conf" "$D/s.log")"
		topo_wait_log "$D/s.log" 'sockets bound' 20 || true
		rp="$(topo_dnsmasq relay "$CASE_BIN" "$D/r.conf" "$D/r.log")"
		topo_wait_log "$D/r.log" 'relay' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac "$mac" \
			--mode discover --opt82 "$opt82" --secs 6 --retrans 2 \
			--out "$D/client.jsonl" >"$D/client.result" 2>&1 || true
		sleep 0.4
		topo_stop_pid "$rp"; topo_stop_pid "$sp"
	}
	o567 o5 02:00:00:71:00:11 0104aabbccdd
	o567 o6 02:00:00:71:00:12 02040000002a
	o567 o7 02:00:00:71:00:13 0104deadbeef
	V5="$(grepf "$W/o5.d/client.jsonl" '"msg": "OFFER"')"
	V6="$(grepf "$W/o6.d/client.jsonl" '"msg": "OFFER"')"
	V7="$(grepf "$W/o7.d/client.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=circuit_remote_tags" \
		"o5_reply=$([ -n "$V5" ] && echo 1 || echo 0)" \
		"o6_reply=$([ -n "$V6" ] && echo 1 || echo 0)" \
		"o7_reply=$([ -n "$V7" ] && echo 1 || echo 0)" \
		"circuit_match_domain=$(getf "$V5" domain)" \
		"remote_match_domain=$(getf "$V6" domain)" \
		"no_match_domain=$(getf "$V7" domain)" \
		"o5_tags=$(grep -m1 'tags:' "$W/o5.d/s.log" 2>/dev/null | sed 's/.*tags: //' || echo -)"
	case_check "r$CASE_RUN.O5_circuitid_tag_fires" "from-circuit" "$(getf "$V5" domain)"
	case_check "r$CASE_RUN.O6_remoteid_tag_fires" "from-remote" "$(getf "$V6" domain)"
	case_check "r$CASE_RUN.O7_nonmatching_circuitid_no_tag" "-" "$(getf "$V7" domain)"
	case_check_match "r$CASE_RUN.O5_logged_circ_tag" 'tags: .*circ' "$(cat "$W/o5.d/s.log" 2>/dev/null || echo '')"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ------------------------------------------------- O8 giaddr=0 + 82 的 server 行为
	topo_pair 10.71.3.1/24 02:00:00:71:00:21
	cat >"$W/s3.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.71.3.50,10.71.3.99,255.255.255.0,1h
dhcp-leasefile=$W/s3.leases
no-ping
log-dhcp
EOF
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s3.conf" "$W/s3.log")"
	topo_wait_log "$W/s3.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:21 \
		--mode discover --opt82 0104aabbccdd --secs 5 --out "$W/o8.jsonl" \
		>"$W/o8.result" 2>&1 || true
	topo_stop_pid "$SPID"
	V8="$(grepf "$W/o8.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=giaddr0_with_82" \
		"offer=$(getf "$V8" msg)" "yiaddr=$(getf "$V8" yiaddr)" \
		"echoed_82=$(getf "$V8" opt82_hex)" \
		"log=$(grep -E 'DHCPDISCOVER|agent' "$W/s3.log" | head -3 | tr '\n' '|')"
	# 实测记录：dnsmasq 作为 server 不因 giaddr=0 且带 82 而丢弃
	case_check "r$CASE_RUN.O8_giaddr0_with_82_still_answered" "OFFER" "$(getf "$V8" msg)"
	case_check "r$CASE_RUN.O8_82_echoed_back" "01:04:aa:bb:cc:dd" "$(getf "$V8" opt82_hex)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ------------------------------------------------- O9 --dhcp-proxy server-id override
	build3 10.71.1.1/24 10.71.2.1/24 10.71.2.2/24
	cat >"$W/s4.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.71.1.50,10.71.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s4.leases
no-ping
log-dhcp
EOF
	cat >"$W/r4.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.71.1.1,10.71.2.2
dhcp-leasefile=$W/r4.leases
log-dhcp
EOF
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s4.conf" "$W/s4.log")"
	topo_wait_log "$W/s4.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r4.conf" "$W/r4.log")"
	topo_wait_log "$W/r4.log" 'relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:31 \
		--mode discover --secs 5 --out "$W/o9a.jsonl" >"$W/o9a.result" 2>&1 || true
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	# 加 --dhcp-proxy 再来一次
	cat >>"$W/s4.conf" <<EOF
dhcp-proxy
EOF
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s4.conf" "$W/s4b.log")"
	topo_wait_log "$W/s4b.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r4.conf" "$W/r4b.log")"
	topo_wait_log "$W/r4b.log" 'relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:32 \
		--mode discover --secs 5 --out "$W/o9b.jsonl" >"$W/o9b.result" 2>&1 || true
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	V9A="$(grepf "$W/o9a.jsonl" '"msg": "OFFER"')"
	V9B="$(grepf "$W/o9b.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=dhcp_proxy" \
		"without_proxy_server_id=$(getf "$V9A" server_id)" \
		"with_proxy_server_id=$(getf "$V9B" server_id)"
	# 默认：server-id 是 server 自己的地址（10.71.2.2）
	case_check "r$CASE_RUN.O9_default_server_id" "10.71.2.2" "$(getf "$V9A" server_id)"
	# --dhcp-proxy：server-id 被改写为 relay 地址（客户端后续单播都走 relay）
	case_check "r$CASE_RUN.O9_proxy_server_id_is_relay" "10.71.1.1" "$(getf "$V9B" server_id)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ------------------------------------------------- O10 回包 ingress 过滤
	build3 10.71.1.1/24 10.71.2.1/24 10.71.2.2/24
	# 再加一个"旁路"接口：rsrv1 在 relay 里，但 server 不通过它通信
	topo_spawn_netns side
	topo_veth relay rsrv1 side side0
	topo_lo side
	topo_ip relay 10.71.9.1/24 rsrv1
	topo_ip side 10.71.9.2/24 side0
	topo_up relay rsrv1; topo_up side side0
	cat >"$W/s5.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.71.1.50,10.71.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s5.leases
no-ping
log-dhcp
EOF
	# 第三参数指定 rsrv0（正确接口）
	cat >"$W/r5ok.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.71.1.1,10.71.2.2,rsrv0
dhcp-leasefile=$W/r5ok.leases
log-dhcp
EOF
	# 第三参数指定 rsrv1（错误的 server-facing 接口）
	cat >"$W/r5bad.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.71.1.1,10.71.2.2,rsrv1
dhcp-leasefile=$W/r5bad.leases
log-dhcp
EOF
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s5.conf" "$W/s5.log")"
	topo_wait_log "$W/s5.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r5ok.conf" "$W/r5ok.log")"
	topo_wait_log "$W/r5ok.log" 'relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:41 \
		--mode discover --secs 5 --out "$W/o10ok.jsonl" >"$W/o10ok.result" 2>&1 || true
	topo_stop_pid "$RPID"
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r5bad.conf" "$W/r5bad.log")"
	topo_wait_log "$W/r5bad.log" 'relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:71:00:42 \
		--mode discover --secs 5 --out "$W/o10bad.jsonl" >"$W/o10bad.result" 2>&1 || true
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	OK10="$(grepf "$W/o10ok.jsonl" '"msg": "OFFER"')"
	BAD10="$(grepf "$W/o10bad.jsonl" '"msg": "OFFER"')"
	# 探针会重传 DISCOVER，所以不能按 OFFER 条数计数；按 xid 去重统计
	SRV_XIDS="$(grep -o 'DHCPDISCOVER(seth0)' "$W/s5.log" | wc -l | tr -d ' ')"
	SRV_DISTINCT="$(python3 - "$W/s5.log" <<'PY2'
import re, sys
seen = set()
for line in open(sys.argv[1]):
    m = re.search(r"dnsmasq-dhcp\[\d+\]: (\d+) DHCPDISCOVER", line)
    if m:
        seen.add(m.group(1))
print(len(seen))
PY2
)"
	case_obs "run=$CASE_RUN" "phase=reply_ingress_filter" \
		"correct_iface_offer=$(getf "$OK10" msg)" \
		"wrong_iface_offer=$(getf "$BAD10" msg)" \
		"server_discover_lines=$SRV_XIDS" "server_distinct_xid=$SRV_DISTINCT"
	case_check "r$CASE_RUN.O10_correct_ingress_forwards" "OFFER" "$(getf "$OK10" msg)"
	# server 对两次 DISCOVER 都应答了（两行 DHCPOFFER），但 relay 只转发了合法的那个
	# server 对两个客户端的 DISCOVER 都做了处理（两个不同 xid）
	case_check "r$CASE_RUN.O10_server_answered_both" "2" "$SRV_DISTINCT"
	case_check "r$CASE_RUN.O10_wrong_ingress_dropped" "-" "$(getf "$BAD10" msg)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3
done

case_end
