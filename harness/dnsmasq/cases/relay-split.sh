#!/usr/bin/env bash
# cases/relay-split.sh
#
# 用例：DHCPv4 split-relay（--dhcp-split-relay）的双向地址语义、option 82 注入/剥离、
#       回包路径，以及 RFC 3527 subnet-select 对地址分配的影响。
#
# 拓扑与 relay-giaddr.sh 相同（client / relay / server 三 netns）：
#
#   [client] ceth0 (无地址) == rcli0 10.10.1.1/24 [relay] rsrv0 10.20.1.1/24 == seth0 10.20.1.2/24 [server]
#
#   relay: dhcp-split-relay=10.10.1.1,10.20.1.2,rsrv0
#          第一项 = client-facing 地址（决定客户端子网）
#          第二项 = server 地址
#          第三项 = server-facing 接口（其地址进 giaddr）
#   server: 两个 range：10.10.1.50-99（客户端真实网段）与 10.30.1.50-99（无关网段）。
#          server 上既没有 10.10.1.0/24 也没有 10.30.1.0/24 的接口，
#          giaddr(10.20.1.1) 也不在任何一个 range 里 → 只能靠 option 82 subnet-select 选中。
#
# 断言（对照 src/rfc2131.c relay_upstream4 3068-3215 / relay_reply4 3227-3265）：
#   1. relay→server 的 giaddr == relay 的 server-facing 地址（不是 client-facing）
#   2. relay→server 注入 option 82，含子选项 5(subnet-select)/11(serverid-override)/
#      10(flags)/2(remote-id)，其中 5 与 11 == client-facing 地址，
#      2 == client-facing 接口的 ifindex（大端）
#   3. server 用 subnet-select 选网段 → 分配的地址落在 10.10.1.x（不是 10.30.1.x）
#   4. server 回包的 server-id 被 11 覆盖为 client-facing 地址（不是 server 自身地址）
#   5. server 回包目的地址 == giaddr == relay 的 server-facing 地址
#   6. relay 转发给客户端时报文里的 option 82 已被删除（对照 RFC 3046 §2.1 的剥离要求）
#   7. 客户端收到的 OFFER/ACK 的 giaddr 仍为 10.20.1.1（relay 不改写回程 giaddr）
#   8. 客户端最终拿到 ACK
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

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	: >"$W/relay.log"
	: >"$W/server.log"

	topo_spawn_netns cli
	topo_spawn_netns relay
	topo_spawn_netns srv
	topo_veth cli ceth0 relay rcli0
	topo_veth relay rsrv0 srv seth0
	topo_lo cli; topo_lo relay; topo_lo srv
	topo_ip relay 10.10.1.1/24 rcli0
	topo_ip relay 10.20.1.1/24 rsrv0
	topo_ip srv 10.20.1.2/24 seth0
	topo_mac cli ceth0 02:00:00:0a:00:02
	topo_up relay rcli0; topo_up relay rsrv0; topo_up srv seth0; topo_up cli ceth0
	topo_route srv 10.10.1.0/24 10.20.1.1
	topo_route srv 10.30.1.0/24 10.20.1.1

	cat >"$W/server.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.10.1.50,10.10.1.99,255.255.255.0,1h
dhcp-range=10.30.1.50,10.30.1.99,255.255.255.0,1h
dhcp-option=option:router,10.10.1.1
dhcp-leasefile=$W/server.leases
no-ping
log-dhcp
EOF
	cat >"$W/relay.conf" <<EOF
port=0
no-resolv
no-hosts
dhcp-split-relay=10.10.1.1,10.20.1.2,rsrv0
dhcp-leasefile=$W/relay.leases
log-dhcp
EOF

	topo_run srv "$CASE_BIN" --test --conf-file="$W/server.conf" >"$W/test-server.log" 2>&1 ||
		{ cat "$W/test-server.log"; case_check srv_conf ok fail; continue; }
	topo_run relay "$CASE_BIN" --test --conf-file="$W/relay.conf" >"$W/test-relay.log" 2>&1 ||
		{ cat "$W/test-relay.log"; case_check relay_conf ok fail; continue; }

	# 抓 server-facing 双向 + client 侧
	topo_run srv python3 "$PROBE" sniff --iface seth0 --secs 14 --out "$W/sniff-srv.jsonl" >/dev/null 2>&1 & SN1=$!
	topo_run cli python3 "$PROBE" sniff --iface ceth0 --secs 14 --out "$W/sniff-cli.jsonl" >/dev/null 2>&1 & SN2=$!
	topo_run relay ip -o link show >"$W/relay-links.txt" 2>&1
	# rcli0 在 relay netns 里的 ifindex；remote-id 子选项就是它的大端 4 字节
	CLI_IFINDEX_NUM="$(sed -n 's/^\([0-9]\+\): rcli0[@:].*/\1/p' "$W/relay-links.txt" | head -1)"
	[ -n "$CLI_IFINDEX_NUM" ] || CLI_IFINDEX_NUM="?"
	sleep 0.6

	SPID="$(topo_dnsmasq srv "$CASE_BIN" "$W/server.conf" "$W/server.log")"
	topo_wait_log "$W/server.log" 'sockets bound' 20 || true
	RPID="$(topo_dnsmasq relay "$CASE_BIN" "$W/relay.conf" "$W/relay.log")"
	topo_wait_log "$W/relay.log" 'sockets bound|relay' 20 || true
	sleep 0.4

	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:0a:00:02 \
		--mode dora --hostname splitcli --secs 8 --out "$W/client.jsonl" \
		>"$W/client.result" 2>&1 || true
	sleep 0.8

	topo_stop_pid "$RPID"
	topo_stop_pid "$SPID"
	wait "$SN1" "$SN2" 2>/dev/null || true

	echo "---- run$CASE_RUN client ----"; cat "$W/client.result"
	echo "---- run$CASE_RUN relay log ----"; grep -E 'relay|DHCP' "$W/relay.log" | head -10 || true
	echo "---- run$CASE_RUN server log ----"; grep -E 'DHCP|agent-info|tags' "$W/server.log" | head -20 || true

	# 从 server-facing 抓包中区分方向
	TO_SRV="$(grep -m1 '"ip_src": "10.20.1.1"' "$W/sniff-srv.jsonl" 2>/dev/null || true)"
	FROM_SRV="$(grep -m1 '"ip_src": "10.20.1.2".*"msg": "OFFER"' "$W/sniff-srv.jsonl" 2>/dev/null || true)"
	[ -n "$FROM_SRV" ] || FROM_SRV="$(grep -m1 '"msg": "OFFER"' "$W/sniff-srv.jsonl" 2>/dev/null || true)"
	CLI_RX="$(grep -m1 '"ev": "rx".*"msg": "OFFER"' "$W/sniff-cli.jsonl" 2>/dev/null || true)"
	[ -n "$CLI_RX" ] || CLI_RX="$(grep -m1 '"msg": "OFFER"' "$W/sniff-cli.jsonl" 2>/dev/null || true)"
	CLI_ACK="$(grep -m1 '"msg": "ACK"' "$W/sniff-cli.jsonl" 2>/dev/null || true)"

	# 分解 option 82 子选项
	if [ -n "$TO_SRV" ]; then
		O82="$(printf '%s' "$TO_SRV" | python3 -c '
import json,sys
d=json.load(sys.stdin); print(d.get("opt82_hex","-"))')"
		O82_JSON="$(printf '%s' "$TO_SRV" | python3 -c '
import json,sys
d=json.load(sys.stdin); print(json.dumps(d.get("opt82",{}),sort_keys=True))')"
	else
		O82="-"; O82_JSON="{}"
	fi
	sub() { printf '%s' "$O82_JSON" | python3 -c '
import json,sys
d=json.load(sys.stdin); print(d.get(sys.argv[1],"-"))' "$1" 2>/dev/null || echo "-"; }
	# subnet-select(5)/serverid-override(11) 是 4 字节地址的 hex
	SUB5="$(sub 5)"; SUB11="$(sub 11)"; SUB10="$(sub 10)"; SUB2="$(sub 2)"

	case_obs "run=$CASE_RUN" "relay_to_server:giaddr=$(getf "$TO_SRV" giaddr)" \
		"hops=$(getf "$TO_SRV" hops)" "ipsrc=$(getf "$TO_SRV" ip_src)" \
		"opt82=$O82"
	case_obs "run=$CASE_RUN" "opt82_subopts:sub5_subnet_select=$SUB5" "sub11_serverid_override=$SUB11" \
		"sub10_flags=$SUB10" "sub2_remote_id=$SUB2" "client_ifindex=$CLI_IFINDEX_NUM"
	case_obs "run=$CASE_RUN" "server_to_relay:ipdst=$(getf "$FROM_SRV" ip_dst)" \
		"server_id=$(getf "$FROM_SRV" server_id)" "dport=$(getf "$FROM_SRV" udp_dport)" \
		"yiaddr=$(getf "$FROM_SRV" yiaddr)"
	case_obs "run=$CASE_RUN" "relay_to_client:giaddr=$(getf "$CLI_ACK" giaddr)" \
		"opt82=$(getf "$CLI_ACK" opt82_hex)" "yiaddr=$(getf "$CLI_ACK" yiaddr)" \
		"server_id=$(getf "$CLI_ACK" server_id)"

	case_check "r$CASE_RUN.giaddr_is_uplink" "10.20.1.1" "$(getf "$TO_SRV" giaddr)"
	case_check "r$CASE_RUN.opt82_injected" "yes" "$([ -n "$O82" ] && [ "$O82" != "-" ] && echo yes || echo no)"
	case_check "r$CASE_RUN.sub5_is_client_facing" "0a:0a:01:01" "$SUB5"
	case_check "r$CASE_RUN.sub11_is_client_facing" "0a:0a:01:01" "$SUB11"
	case_check "r$CASE_RUN.sub10_flags_present" "00" "$SUB10"
	case_check "r$CASE_RUN.sub2_remote_id_is_ifindex" "$(printf '%08x' "${CLI_IFINDEX_NUM:-0}" | sed 's/\(..\)\(..\)\(..\)\(..\)/\1:\2:\3:\4/')" "$SUB2"
	case_check "r$CASE_RUN.subnet_select_picks_client_net" "10.10.1" "$(getf "$FROM_SRV" yiaddr | cut -d. -f1-3)"
	case_check "r$CASE_RUN.server_id_overridden" "10.10.1.1" "$(getf "$FROM_SRV" server_id)"
	case_check "r$CASE_RUN.reply_dst_is_giaddr" "10.20.1.1" "$(getf "$FROM_SRV" ip_dst)"
	case_check "r$CASE_RUN.opt82_stripped_before_client" "-" "$(getf "$CLI_ACK" opt82_hex)"
	case_check "r$CASE_RUN.client_sees_uplink_giaddr" "10.20.1.1" "$(getf "$CLI_ACK" giaddr)"
	case_check "r$CASE_RUN.client_gets_ack" "ACK" "$(getf "$CLI_ACK" msg)"
	case_check_match "r$CASE_RUN.alloc_in_10_10_1" ' 10\.10\.1\.' "$(cat "$W/server.leases" 2>/dev/null || echo '')"
	case_check_match "r$CASE_RUN.no_10_30_1_lease" '^$|^[^ ]+ [^ ]+ 10\.10\.1\.' "$(cat "$W/server.leases" 2>/dev/null || echo '')"
	case_check_match "r$CASE_RUN.relay_logged_split" 'split-relay' "$(cat "$W/relay.log")"

	topo_cleanup
	_TOPO_NETNS=(); _TOPO_PID=()
	sleep 0.3
done

case_end
