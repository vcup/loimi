#!/usr/bin/env bash
# cases/relay-renew.sh
#
# 用例：relay 之后的续租路径，以及 relay 与 server 在同一 dnsmasq 上的组合。
#
# 对应 NET-V18 的"reply 过滤与 client 续租路径可达分开验收"：
# 回包 ingress 过滤在 relay-option82.sh 的 O10 已单独验收，本用例只看续租可达性。
#
# 拓扑：client / relay / server 三 netns，client 侧另有地址用于单播。
#
#   [client] ceth0 == rcli0 10.73.1.1/24 [relay] rsrv0 10.73.2.1/24 == seth0 10.73.2.2/24 [server]
#
# R1  经 relay 拿到租约（giaddr=10.73.1.1，server-id=10.73.2.2）
# R2  客户端拿到租约后把地址配到接口，直接单播 RENEWING 到 server（不经 relay）
#     → server 是否接受（man page：普通 relay 只转发交互的前段）
# R3  relay 侧是否看到这次续租（普通 relay 不应看到）
# R4  server 加 --dhcp-proxy 后 server-id 变成 relay 地址；客户端的 RENEWING 单播到
#     relay 地址 → relay 侧是否真的转发（"full proxy" 语义）
# R5  同一 dnsmasq 同时在 client-facing 接口配 dhcp-range 与 dhcp-relay
#     → man page 说"relay 优先"，实测记录谁生效
#
# 证据边界：合成报文 + 隔离 netns，不判定 RFC 合规性。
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

build3() {
	topo_spawn_netns cli
	topo_spawn_netns relay
	topo_spawn_netns srv
	topo_veth cli ceth0 relay rcli0
	topo_veth relay rsrv0 srv seth0
	topo_lo cli; topo_lo relay; topo_lo srv
	topo_ip relay 10.73.1.1/24 rcli0
	topo_ip relay 10.73.2.1/24 rsrv0
	topo_ip srv 10.73.2.2/24 seth0
	topo_mac cli ceth0 02:00:00:73:00:01
	topo_up relay rcli0; topo_up relay rsrv0; topo_up srv seth0; topo_up cli ceth0
	topo_route srv 10.73.1.0/24 10.73.2.1
}
srv_mac() { topo_run srv ip -o link show seth0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p'; }
relay_rsrv_mac() { topo_run relay ip -o link show rsrv0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p'; }
# 客户端单播的下一跳是 relay 的 client-facing 网卡
relay_cli_mac() { topo_run relay ip -o link show rcli0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p'; }

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"

	# ---------------------------------------------------------- R1..R3
	build3
	cat >"$W/s.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.73.1.50,10.73.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s.leases
no-ping
log-dhcp
EOF
	cat >"$W/r.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.73.1.1,10.73.2.2
dhcp-leasefile=$W/r.leases
log-dhcp
EOF
	topo_run relay python3 "$PROBE" sniff --iface rsrv0 --secs 16 --out "$W/sn-rsrv.jsonl" >/dev/null 2>&1 & SN=$!
	sleep 0.5
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s.conf" "$W/s.log")"
	topo_wait_log "$W/s.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r.conf" "$W/r.log")"
	topo_wait_log "$W/r.log" 'relay' 20 || true

	# R1 经 relay 完成 DORA
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:73:00:01 \
		--mode dora --hostname renew-cli --secs 6 --out "$W/r1.jsonl" \
		>"$W/r1.result" 2>&1 || true
	R1_ACK="$(grepf "$W/r1.jsonl" '"msg": "ACK"')"
	LEASE_ADDR="$(getf "$R1_ACK" yiaddr)"
	SID="$(getf "$R1_ACK" server_id)"

	# R2 客户端把租约地址挂到接口，直接单播续租到 server 自身地址
	if [ "$LEASE_ADDR" != "-" ]; then
		topo_run cli ip addr flush dev ceth0 2>/dev/null || true
		topo_ip cli "$LEASE_ADDR/24" ceth0
		topo_run cli ip route add 10.73.2.0/24 via 10.73.1.1 2>/dev/null || true
	fi
	SLEEP_BEFORE="$(grep -c 'DHCPREQUEST' "$W/r.log" || true)"
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:73:00:01 \
		--mode request-renew --ciaddr "$LEASE_ADDR" --dstip 10.73.2.2 \
		--dstmac "$(relay_cli_mac)" --client-id auto --secs 5 \
		--out "$W/r2.jsonl" >"$W/r2.result" 2>&1 || true
	sleep 0.5
	R2_ACK="$(grepf "$W/r2.jsonl" '"msg": "ACK"')"
	R2_NAK="$(grepf "$W/r2.jsonl" '"msg": "NAK"')"

	# R3 relay 在续租时是否看到报文（比对 relay 日志里的 DHCP 行）
	RELAY_SAW="$(grep -c 'DHCP' "$W/r.log" || true)"
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	wait "$SN" 2>/dev/null || true
	R2_SEEN_BY_RELAY="$(grep -c '"src": "10.73.1' "$W/sn-rsrv.jsonl" 2>/dev/null || true)"
	# 从 service 侧抓包分出 DORA 与续租（xid 不同）
	DORA_XID="$(getf "$R1_ACK" xid)"
	RENEW_FRAMES="$(grep -v -- "$DORA_XID" "$W/sn-rsrv.jsonl" 2>/dev/null | grep -c . || true)"

	case_obs "run=$CASE_RUN" "phase=relay_then_direct_renew" \
		"R1_ack=$(getf "$R1_ACK" msg)" "lease=$LEASE_ADDR" "server_id=$SID" \
		"R1_giaddr=$(getf "$R1_ACK" giaddr)"
	case_obs "run=$CASE_RUN" "phase=relay_then_direct_renew" \
		"R2_ack=$(getf "$R2_ACK" msg)" "R2_nak=$(getf "$R2_NAK" msg)" \
		"R2_addr=$(getf "$R2_ACK" yiaddr)" \
		"relay_log_dhcp_lines=$RELAY_SAW" "relay_saw_extra_frames=$RENEW_FRAMES"
	case_check "r$CASE_RUN.R1_lease_via_relay" "ACK" "$(getf "$R1_ACK" msg)"
	case_check "r$CASE_RUN.R1_giaddr" "10.73.1.1" "$(getf "$R1_ACK" giaddr)"
	# 关键：租约经 relay 拿到后，客户端直接单播续租给 server 仍应成功
	case_check "r$CASE_RUN.R2_direct_renew_accepted" "ACK" "$(getf "$R2_ACK" msg)"
	case_check "r$CASE_RUN.R2_same_address" "$LEASE_ADDR" "$(getf "$R2_ACK" yiaddr)"
	case_check_match "r$CASE_RUN.R2_server_logged_renew" 'DHCPREQUEST' "$(cat "$W/s.log")"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------------------------------------------------- R4 --dhcp-proxy 续租走 relay
	build3
	cat >"$W/s2.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.73.1.50,10.73.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s2.leases
no-ping
log-dhcp
dhcp-proxy
EOF
	cat >"$W/r2.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.73.1.1,10.73.2.2
dhcp-leasefile=$W/r2.leases
log-dhcp
EOF
	topo_run relay python3 "$PROBE" sniff --iface rsrv0 --secs 16 --out "$W/sn-rsrv2.jsonl" >/dev/null 2>&1 & SN=$!
	sleep 0.5
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s2.conf" "$W/s2.log")"
	topo_wait_log "$W/s2.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r2.conf" "$W/r2.log")"
	topo_wait_log "$W/r2.log" 'relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:73:00:02 \
		--mode dora --hostname proxy-cli --secs 6 --out "$W/r4a.jsonl" \
		>"$W/r4a.result" 2>&1 || true
	A4="$(grepf "$W/r4a.jsonl" '"msg": "ACK"')"
	PX_ADDR="$(getf "$A4" yiaddr)"; PX_SID="$(getf "$A4" server_id)"
	[ -n "$PX_ADDR" ] || PX_ADDR=10.73.1.50
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	topo_ip cli "$PX_ADDR/24" ceth0
	# 续租单播到 server-id（在 proxy 模式下是 relay 地址 10.73.1.1）
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:73:00:02 \
		--mode request-renew --ciaddr "$PX_ADDR" --dstip "$PX_SID" \
		--dstmac "$(topo_run relay ip -o link show rcli0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p')" \
		--client-id auto --secs 5 --out "$W/r4b.jsonl" >"$W/r4b.result" 2>&1 || true
	sleep 0.8
	B4="$(grepf "$W/r4b.jsonl" '"msg": "ACK"')"
	B4N="$(grepf "$W/r4b.jsonl" '"msg": "NAK"')"
	RENEW_TO_RELAY_SEEN="$(grep -c '"msg": "REQUEST"' "$W/sn-rsrv2.jsonl" 2>/dev/null || true)"
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	wait "$SN" 2>/dev/null || true
	case_obs "run=$CASE_RUN" "phase=dhcp_proxy_renew" \
		"lease=$PX_ADDR" "server_id=$PX_SID" "renew_ack=$(getf "$B4" msg)" \
		"renew_nak=$(getf "$B4N" msg)" "renrew_forwarded_to_server=$RENEW_TO_RELAY_SEEN"
	case_check "r$CASE_RUN.R4_server_id_is_relay" "10.73.1.1" "$PX_SID"
	case_check "r$CASE_RUN.R4_renew_via_relay_accepted" "ACK" "$(getf "$B4" msg)"
	# 续租报文应当被 relay 补上 giaddr 后再送给 server（抓包里能看到 REQUEST）
	case_check "r$CASE_RUN.R4_renew_seen_on_server_iface" "1" \
		"$([ "${RENEW_TO_RELAY_SEEN:-0}" -ge 1 ] && echo 1 || echo 0)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3

	# ---------------------------------------------------------- R5 relay 优先于 server
	build3
	cat >"$W/s3.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.73.1.50,10.73.1.99,255.255.255.0,1h
dhcp-leasefile=$W/s3.leases
no-ping
log-dhcp
EOF
	# relay 进程同时在 rcli0 上配一个 range（同一接口既 server 又 relay）
	cat >"$W/r3.conf" <<EOF
port=0
no-resolv
no-hosts
interface=rcli0
bind-interfaces
dhcp-range=10.73.1.100,10.73.1.120,255.255.255.0,1h
dhcp-relay=10.73.1.1,10.73.2.2
dhcp-leasefile=$W/r3.leases
log-dhcp
self-relay-test
EOF
	sed -i '/^self-relay-test$/d' "$W/r3.conf"
	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/s3.conf" "$W/s3.log")"
	topo_wait_log "$W/s3.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/r3.conf" "$W/r3.log")"
	topo_wait_log "$W/r3.log" 'sockets bound|relay' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:73:00:03 \
		--mode dora --hostname both-roles --secs 6 --out "$W/r5.jsonl" \
		>"$W/r5.result" 2>&1 || true
	sleep 0.5
	topo_stop_pid "$RPID"; topo_stop_pid "$SPID"
	A5="$(grepf "$W/r5.jsonl" '"msg": "ACK"')"
	# 谁的地址池应答？relay 自己的 100-120 还是 server 的 50-99？
	SERVED_BY="?"
	case "$(getf "$A5" yiaddr)" in
		10.73.1.1[0-2][0-9]) SERVED_BY=local_server ;;
		10.73.1.[5-9][0-9]) SERVED_BY=relayed_server ;;
	esac
	case_obs "run=$CASE_RUN" "phase=relay_and_server_same_iface" \
		"ack=$(getf "$A5" msg)" "yiaddr=$(getf "$A5" yiaddr)" "served_by=$SERVED_BY" \
		"relay_log=$(grep -cE 'DHCP relay at' "$W/r3.log" || true)" \
		"local_lease=$(cat "$W/r3.leases" 2>/dev/null | head -1)" \
		"remote_lease=$(cat "$W/s3.leases" 2>/dev/null | head -1)"
	# 实测：同一接口同时配 dhcp-range 与 dhcp-relay 时，dnsmasq 两边都做——
	# relay 把 DISCOVER 转给上游 server（relay 日志有 "relay at"），
	# 同时本地 server 也用它自己的池回了 OFFER，客户端最终选了本地那条。
	# 这与 man page "the relay function will take precedence" 的字面表述不一致（见报告）。
	case_check "r$CASE_RUN.R5_relay_forwarded_anyway" "1" \
		"$([ "$(grep -cE 'DHCP relay at' "$W/r3.log" || true)" -ge 1 ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.R5_local_server_also_answered" "1" \
		"$([ -n "$(cat "$W/r3.leases" 2>/dev/null)" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.R5_client_took_local_offer" "local_server" "$SERVED_BY"
	case_obs "run=$CASE_RUN" "phase=dual_role_detail" \
		"remote_offer_seen=$([ -n "$(grep -m1 '10.73.2.2' "$W/r5.jsonl" 2>/dev/null)" ] && echo 1 || echo 0)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.3
done

case_end
