#!/usr/bin/env bash
# cases/relay-giaddr.sh
#
# 用例：DHCPv4 单播 relay（--dhcp-relay）的 giaddr 注入与回包路径。
#
# 拓扑（三个 netns，client / relay / server 各一个）：
#
#   [client ns]  ceth0 10.0.0.0/24 无地址  ==veth==  rcli0 10.10.1.1/24 [relay ns]
#   [relay ns]   rsrv0 10.20.1.1/24        ==veth==  seth0 10.20.1.2/24 [server ns]
#
#   relay: dnsmasq --dhcp-relay=10.10.1.1,10.20.1.2（无 dhcp-range，纯 relay）
#   server: dnsmasq dhcp-range=10.10.1.50-99（不与任何本地接口同网段，只能靠 giaddr 选中）
#
# 断言（对照 src/dhcp.c relay_upstream4 / relay_reply4、src/rfc2131.c:3058/3227）：
#   1. relay→server 帧的 BOOTP giaddr == relay 的 client-facing 地址，hops 递增 1
#   2. relay→server 帧的 IP 源地址 == local(circuit) 地址（不是 server-facing 地址）
#   3. server 回包 IP 目的地址 == giaddr（relay），UDP 目的端口 67（不是广播）
#   4. relay 把应答转发回 client-facing 接口，目的 255.255.255.255:68
#   5. 客户端最终拿到 ACK，且转发回来的报文里 giaddr 仍为 relay 地址
#   6. 客户端看到的 option 82：单播 relay 未配置注入 → 不应出现
#   7. 服务端日志按 relay 地址记录（DHCPOFFER/ACK 出现在 server netns）
#
# 该用例不构成 RFC 2119/2131/3046 合规判定，只记录这一份二进制的报文行为。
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

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	: >"$W/relay.log"
	: >"$W/server.log"

	# ---- 拓扑
	topo_spawn_netns cli
	topo_spawn_netns relay
	topo_spawn_netns srv
	topo_veth cli ceth0 relay rcli0
	topo_veth relay rsrv0 srv seth0
	topo_lo cli
	topo_lo relay
	topo_lo srv
	topo_ip relay 10.10.1.1/24 rcli0
	topo_ip relay 10.20.1.1/24 rsrv0
	topo_ip srv 10.20.1.2/24 seth0
	topo_mac cli ceth0 02:00:00:0a:00:01
	# 先起链路再配路由：链路 down 时 nexthop 解析不到，ip route add 会 EINVAL。
	topo_up relay rcli0
	topo_up relay rsrv0
	topo_up srv seth0
	topo_up cli ceth0
	topo_route srv 10.10.1.0/24 10.20.1.1

	cat >"$W/server.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.10.1.50,10.10.1.99,255.255.255.0,1h
dhcp-option=option:router,10.10.1.1
dhcp-option=option:dns-server,10.20.1.2
dhcp-leasefile=$W/server.leases
# no-ping：默认的冲突探测会在给出 OFFER 前 ping 候选地址约 3s（PING_WAIT），
# 与本用例要观察的 relay 转发无关，却会把首包时序拉长到接近客户端等待上限。
# --no-ping 的 0.000s vs 3.004s 已有既有 W 结论，这里只关掉它以免污染 relay 观察。
no-ping
log-dhcp
EOF
	cat >"$W/relay.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-relay=10.10.1.1,10.20.1.2
dhcp-leasefile=$W/relay.leases
log-dhcp
EOF

	topo_run srv "$CASE_BIN" --test --conf-file="$W/server.conf" >"$W/test-server.log" 2>&1 ||
		{ cat "$W/test-server.log"; case_check srv_conf ok fail; continue; }
	topo_run relay "$CASE_BIN" --test --conf-file="$W/relay.conf" >"$W/test-relay.log" 2>&1 ||
		{ cat "$W/test-relay.log"; case_check relay_conf ok fail; continue; }

	# ---- 嗅探器：分别在 client / relay / server 三个 netns 抓
	topo_run cli python3 "$PROBE" sniff --iface ceth0 --secs 14 --out "$W/sniff-cli.jsonl" >/dev/null 2>&1 &
	SN1=$!
	topo_run relay python3 "$PROBE" sniff --iface rcli0 --secs 14 --out "$W/sniff-relay-cli.jsonl" >/dev/null 2>&1 &
	SN2=$!
	topo_run relay python3 "$PROBE" sniff --iface rsrv0 --secs 14 --out "$W/sniff-relay-srv.jsonl" >/dev/null 2>&1 &
	SN3=$!
	topo_run srv python3 "$PROBE" sniff --iface seth0 --secs 14 --out "$W/sniff-srv.jsonl" >/dev/null 2>&1 &
	SN4=$!
	sleep 0.8

	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/server.conf" "$W/server.log")"
	topo_wait_log "$W/server.log" 'DHCP, sockets bound' 20 || echo "WARN server 未就绪" >&2
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/relay.conf" "$W/relay.log")"
	topo_wait_log "$W/relay.log" 'DHCP, sockets bound|relay' 20 || echo "WARN relay 未就绪" >&2
	sleep 0.5

	# ---- 客户端 DORA
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:0a:00:01 \
		--mode dora --hostname relaycli --secs 8 --out "$W/client.jsonl" \
		>"$W/client.result" 2>&1 || true

	sleep 1
	topo_stop_pid "$RPID"
	topo_stop_pid "$SPID"
	wait "$SN1" "$SN2" "$SN3" "$SN4" 2>/dev/null || true

	# ---- 提取
	first() { grep -m1 -- "$2" "$1" 2>/dev/null || true; }
	echo "---- run$CASE_RUN client ----"
	cat "$W/client.result"
	echo "---- run$CASE_RUN relay log (DHCP) ----"
	grep -E 'DHCP|relay' "$W/relay.log" | head -20 || true
	echo "---- run$CASE_RUN server log (DHCP) ----"
	grep -E 'DHCP' "$W/server.log" | head -20 || true

	R2S="$(first "$W/sniff-srv.jsonl" '"msg": "DISCOVER"')"
	S2R="$(first "$W/sniff-srv.jsonl" '"ev": "rx".*"msg": "OFFER"')"
	[ -n "$S2R" ] || S2R="$(grep -m1 '"msg": "OFFER"' "$W/sniff-srv.jsonl" 2>/dev/null || true)"
	R2C="$(grep -m1 '"udp_dport": 68' "$W/sniff-cli.jsonl" 2>/dev/null || true)"
	ACK="$(grep -m1 '"msg": "ACK"' "$W/sniff-cli.jsonl" 2>/dev/null || true)"

	jsonf() { printf '%s' "$1" | python3 -c 'import json,sys; d=json.load(sys.stdin) if sys.stdin.isatty()==False else {}; print("")' 2>/dev/null || true; }
	# 用 python 从 JSON 行里取一个字段
	getf() {
		printf '%s' "$1" | python3 -c '
import json,sys
line=sys.stdin.read().strip()
if not line: print("-"); raise SystemExit
try: d=json.loads(line)
except Exception: print("-"); raise SystemExit
key=sys.argv[1]
v=d.get(key,"-")
if isinstance(v,list): v=",".join(map(str,v))
print(v)
' "$2" 2>/dev/null || echo "-"
	}

	relay_giaddr="$(getf "$R2S" giaddr)"
	relay_hops="$(getf "$R2S" hops)"
	relay_ipsrc="$(getf "$R2S" ip_src)"
	relay_ipdst="$(getf "$R2S" ip_dst)"
	srv_ipdst="$(getf "$S2R" ip_dst)"
	srv_dport="$(getf "$S2R" udp_dport)"
	cli_ipdst="$(getf "$R2C" ip_dst)"
	cli_dport="$(getf "$R2C" udp_dport)"
	cli_giaddr="$(getf "$ACK" giaddr)"
	cli_opt82="$(getf "$ACK" opt82_hex)"
	cli_yiaddr="$(getf "$ACK" yiaddr)"
	cli_sid="$(getf "$ACK" server_id)"

	case_obs "run=$CASE_RUN" "relay_to_server:giaddr=$relay_giaddr" "hops=$relay_hops" \
		"ipsrc=$relay_ipsrc" "ipdst=$relay_ipdst"
	case_obs "run=$CASE_RUN" "server_to_relay:ipdst=$srv_ipdst" "udp_dport=$srv_dport"
	case_obs "run=$CASE_RUN" "relay_to_client:ipdst=$cli_ipdst" "udp_dport=$cli_dport"
	case_obs "run=$CASE_RUN" "client_ack:yiaddr=$cli_yiaddr" "server_id=$cli_sid" \
		"giaddr=$cli_giaddr" "opt82=$cli_opt82"

	case_check "r$CASE_RUN.giaddr_injected" "10.10.1.1" "$relay_giaddr"
	case_check "r$CASE_RUN.hops_incremented" "1" "$relay_hops"
	case_check "r$CASE_RUN.relay_src_is_client_facing" "10.10.1.1" "$relay_ipsrc"
	case_check "r$CASE_RUN.relay_dst_is_server" "10.20.1.2" "$relay_ipdst"
	case_check "r$CASE_RUN.server_reply_to_giaddr" "10.10.1.1" "$srv_ipdst"
	case_check "r$CASE_RUN.server_reply_port_67" "67" "$srv_dport"
	case_check "r$CASE_RUN.relay_forwards_broadcast" "255.255.255.255" "$cli_ipdst"
	case_check "r$CASE_RUN.relay_forwards_to_68" "68" "$cli_dport"
	case_check "r$CASE_RUN.client_gets_ack" "ACK" "$(getf "$ACK" msg)"
	case_check "r$CASE_RUN.client_sees_relay_giaddr" "10.10.1.1" "$cli_giaddr"
	case_check "r$CASE_RUN.no_opt82_without_config" "-" "$cli_opt82"
	case_check_match "r$CASE_RUN.server_logged_ack" 'DHCPACK' "$(cat "$W/server.log")"
	case_check_match "r$CASE_RUN.lease_written" '10\.10\.1\.' "$(cat "$W/server.leases" 2>/dev/null || echo '')"

	topo_cleanup
	_TOPO_NETNS=()
	_TOPO_PID=()
	sleep 0.3
done

case_end
