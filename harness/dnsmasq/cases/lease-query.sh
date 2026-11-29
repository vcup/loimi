#!/usr/bin/env bash
# cases/lease-query.sh
#
# 用例：RFC 4388 leasequery 分支（--leasequery）在这份二进制上的可观察行为。
#
# 背景（src/dhcp.c:251-260 的非标准扩展 + src/rfc2131.c:1067-1240 的 DHCPLEASEQUERY 分支）：
#   * 请求方（"relay"）以 UDP 单播把 DHCPLEASEQUERY（message-type 10）发到服务端 67。
#   * dnsmasq 用 giaddr==255.255.255.255 这个非标准约定表示"回给请求的源地址"：
#     它在 dhcp.c 里把 giaddr 清 0 并置 is_relay_use_source，回包时恢复原值并单播回源。
#   * giaddr 是普通地址时 leasequery 根本不应答（leasequery_source==0 → return 0）。
#   * 允许来源可用 --leasequery=<addr>[/prefix] 限定。
#
# L1  配 --leasequery，giaddr=255.255.255.255，按 ciaddr 查已存在的租约 → LEASEACTIVE
# L2  同上，ciaddr 查一个未被分配的池地址 → LEASEUNASSIGNED
# L3  同上，ciaddr 查一个池外地址 → LEASEUNKNOWN
# L4  未配 --leasequery → 完全不应答
# L5  配 --leasequery 但 giaddr 是普通地址 → 不应答（leasequery_source==0）
# L6  --leasequery=<允许网段> 且源地址在网段内 → 应答；源地址在网段外 → 不应答
# L7  应答报文里的 54/51/61/12 等字段是否按请求的 PRL 返回
# L8  租约文件里是否持久化 agent-info / vendorclass（--leasequery 的附加数据）
#
# 证据边界：合成 leasequery 报文 + 隔离 netns。不是 RFC 4388 合规判定。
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

# lq <workdir> <tag> <client args...>：在 pair 拓扑上发 leasequery
lq() {
	local W="$1" tag="$2"
	shift 2
	topo_run cli python3 "$PROBE" client --iface ceth0 --mode leasequery \
		--out "$W/$tag.jsonl" "$@" >"$W/$tag.result" 2>&1 || true
}

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	# server: 10.72.0.1/24；relay/查询方地址 10.72.0.2（挂在 client 侧 ceth0 上）
	topo_pair 10.72.0.1/24 02:00:00:72:00:01
	topo_ip cli 10.72.0.2/24 ceth0

	LQ_LEASE="$W/lq.leases"; : >"$LQ_LEASE"
	cat >"$W/lq.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.72.0.50,10.72.0.99,255.255.255.0,1h
dhcp-leasefile=$LQ_LEASE
no-ping
log-dhcp
leasequery
EOF
	# 预写租约：.60 有效，带 hostname 与 client-id
	now="$(date +%s)"
	printf '%s %s %s %s %s\n' "$((now + 3600))" 02:00:00:72:00:09 10.72.0.60 lqhost 01:02:00:00:72:00:09 >"$LQ_LEASE"

	# ---------------------------------------------------- L1/L2/L3/L7
	topo_dnsmasq srv "$CASE_BIN" "$W/lq.conf" "$W/lq.log" >"$W/lq.pid"
	P="$(cat "$W/lq.pid")"; topo_wait_log "$W/lq.log" 'sockets bound' 20 || true
	lq "$W" l1 --ciaddr 10.72.0.60 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6791 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 4
	lq "$W" l2 --ciaddr 10.72.0.77 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6792 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	lq "$W" l3 --ciaddr 10.72.9.9 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6793 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	topo_stop_pid "$P"
	R1="$(grepf "$W/l1.jsonl" '"msg": "LEASEACTIVE"')"
	R2="$(grepf "$W/l2.jsonl" '"msg": "LEASEUNASSIGNED"')"
	R3="$(grepf "$W/l3.jsonl" '"msg": "LEASEUNKNOWN"')"
	case_obs "run=$CASE_RUN" "phase=leasequery_basic" \
		"L1=$(getf "$R1" msg)" "L1_ciaddr=$(getf "$R1" ciaddr)" \
		"L1_chaddr=$(getf "$R1" chaddr)" "L1_client_id=$(getf "$R1" client_id)" \
		"L1_lease_time=$(getf "$R1" lease_time)" "L1_server_id=$(getf "$R1" server_id)" \
		"L2=$(getf "$R2" msg)" "L3=$(getf "$R3" msg)"
	case_check "r$CASE_RUN.L1_active" "LEASEACTIVE" "$(getf "$R1" msg)"
	case_check "r$CASE_RUN.L1_ciaddr_is_lease_addr" "10.72.0.60" "$(getf "$R1" ciaddr)"
	case_check "r$CASE_RUN.L1_chaddr_is_lease_mac" "02:00:00:72:00:09" "$(getf "$R1" chaddr)"
	case_check "r$CASE_RUN.L1_client_id_returned" "01:02:00:00:72:00:09" "$(getf "$R1" client_id)"
	case_check "r$CASE_RUN.L1_lease_time_returned" "1" \
		"$([ "$(getf "$R1" lease_time)" != "-" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.L2_unassigned" "LEASEUNASSIGNED" "$(getf "$R2" msg)"
	case_check "r$CASE_RUN.L3_unknown" "LEASEUNKNOWN" "$(getf "$R3" msg)"
	case_check_match "r$CASE_RUN.L1_logged" 'DHCPLEASEQUERY' "$(cat "$W/lq.log")"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.25

	# ---------------------------------------------------- L4 未配 leasequery
	topo_pair 10.72.0.1/24 02:00:00:72:00:01
	topo_ip cli 10.72.0.2/24 ceth0
	cp "$LQ_LEASE" "$W/no-lq.leases"
	grep -v '^leasequery$' "$W/lq.conf" | sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$W/no-lq.leases#" >"$W/no-lq.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/no-lq.conf" "$W/no-lq.log" >"$W/no-lq.pid"
	P="$(cat "$W/no-lq.pid")"; topo_wait_log "$W/no-lq.log" 'sockets bound' 20 || true
	lq "$W" l4 --ciaddr 10.72.0.60 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6794 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	topo_stop_pid "$P"
	R4="$(grepf "$W/l4.jsonl" '"msg": "LEASEACTIVE"')"
	R4N="$(grepf "$W/l4.jsonl" '"msg": "NO_REPLY"')"
	case_obs "run=$CASE_RUN" "phase=no_leasequery_option" \
		"active=$([ -n "$R4" ] && echo 1 || echo 0)" "no_reply=$([ -n "$R4N" ] && echo 1 || echo 0)" \
		"logged=$(grep -c DHCPLEASEQUERY "$W/no-lq.log" || true)"
	case_check "r$CASE_RUN.L4_no_reply_without_option" "1" \
		"$([ -z "$R4" ] && [ -n "$R4N" ] && echo 1 || echo 0)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.25

	# ---------------------------------------------------- L5 giaddr 为普通地址
	topo_pair 10.72.0.1/24 02:00:00:72:00:01
	topo_ip cli 10.72.0.2/24 ceth0
	cp "$LQ_LEASE" "$W/g.leases"
	sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$W/g.leases#" "$W/lq.conf" >"$W/g.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/g.conf" "$W/g.log" >"$W/g.pid"
	P="$(cat "$W/g.pid")"; topo_wait_log "$W/g.log" 'sockets bound' 20 || true
	lq "$W" l5 --ciaddr 10.72.0.60 --giaddr 10.72.0.2 \
		--srcip 10.72.0.2 --srcport 6795 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	topo_stop_pid "$P"
	R5="$(grepf "$W/l5.jsonl" '"msg": "LEASEACTIVE"')"
	R5N="$(grepf "$W/l5.jsonl" '"msg": "NO_REPLY"')"
	case_obs "run=$CASE_RUN" "phase=giaddr_normal" \
		"active=$([ -n "$R5" ] && echo 1 || echo 0)" "no_reply=$([ -n "$R5N" ] && echo 1 || echo 0)" \
		"logged=$(grep -c DHCPLEASEQUERY "$W/g.log" || true)"
	case_check "r$CASE_RUN.L5_giaddr_normal_no_reply" "1" \
		"$([ -z "$R5" ] && [ -n "$R5N" ] && echo 1 || echo 0)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.25

	# ---------------------------------------------------- L6 允许来源限定
	topo_pair 10.72.0.1/24 02:00:00:72:00:01
	topo_ip cli 10.72.0.2/24 ceth0
	# 只允许 10.99.0.0/16 的查询来源 → 10.72.0.2 应被拒
	cp "$LQ_LEASE" "$W/lim.leases"
	{ grep -v '^leasequery$' "$W/lq.conf" | sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$W/lim.leases#"
	  echo "leasequery=10.99.0.0/16"; } >"$W/lim.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/lim.conf" "$W/lim.log" >"$W/lim.pid"
	P="$(cat "$W/lim.pid")"; topo_wait_log "$W/lim.log" 'sockets bound' 20 || true
	lq "$W" l6bad --ciaddr 10.72.0.60 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6796 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	topo_stop_pid "$P"
	# 允许查询方所在网段（--leasequery=10.72.0.0/24）→ 应应答。
	# 不用 0.0.0.0/0：is_same_net_prefix 里 (1 << (32-prefix)) 在 prefix=0 时是
	# 未定义行为，实测不应答，这里避开该边界（记入未闭合项）。
	{ grep -v '^leasequery$' "$W/lq.conf" | sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$W/lim.leases#"
	  echo "leasequery=10.72.0.0/24"; } >"$W/all.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/all.conf" "$W/all.log" >"$W/all.pid"
	P="$(cat "$W/all.pid")"; topo_wait_log "$W/all.log" 'sockets bound' 20 || true
	lq "$W" l6ok --ciaddr 10.72.0.60 --giaddr 255.255.255.255 \
		--srcip 10.72.0.2 --srcport 6797 --dstip 10.72.0.1 --mac 02:00:00:72:00:02 --secs 3
	topo_stop_pid "$P"
	R6B="$(grepf "$W/l6bad.jsonl" '"msg": "LEASEACTIVE"')"
	R6O="$(grepf "$W/l6ok.jsonl" '"msg": "LEASEACTIVE"')"
	case_obs "run=$CASE_RUN" "phase=leasequery_acl" \
		"denied_active=$([ -n "$R6B" ] && echo 1 || echo 0)" \
		"allowed_active=$([ -n "$R6O" ] && echo 1 || echo 0)" \
		"denied_log=$(grep -iE 'not permitted' "$W/lim.log" | head -1 || true)"
	case_check "r$CASE_RUN.L6_denied" "1" "$([ -z "$R6B" ] && echo 1 || echo 0)"
	case_check_match "r$CASE_RUN.L6_denied_logged" 'not permitted' "$(cat "$W/lim.log")"
	case_check "r$CASE_RUN.L6_allowed" "LEASEACTIVE" "$(getf "$R6O" msg)"
	topo_cleanup; _TOPO_NETNS=(); _TOPO_PID=(); sleep 0.25

	# ---------------------------------------------------- L8 lease 文件 extras
	topo_pair 10.72.0.1/24 02:00:00:72:00:01
	topo_ip cli 10.72.0.2/24 ceth0
	EX_LEASE="$W/ex.leases"; : >"$EX_LEASE"
	sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$EX_LEASE#" "$W/lq.conf" >"$W/ex.conf"
	# 让客户端经 relay（模拟）带上 82 与 vendor class 走一遍完整 DORA
	topo_dnsmasq srv "$CASE_BIN" "$W/ex.conf" "$W/ex.log" >"$W/ex.pid"
	P="$(cat "$W/ex.pid")"; topo_wait_log "$W/ex.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:72:00:11 \
		--mode dora --hostname extracli --giaddr 10.72.0.2 --opt82 0104cafebabe \
		--vendor-class "PXEClient:Arch:00000" --secs 6 --out "$W/ex-dora.jsonl" \
		>"$W/ex-dora.result" 2>&1 || true
	topo_stop_pid "$P"
	EX_LINE="$(head -1 "$EX_LEASE" 2>/dev/null || echo '')"
	EX_AGENT="$(grep -m1 '^agent-info ' "$EX_LEASE" 2>/dev/null || echo '')"
	EX_VENDOR="$(grep -m1 '^vendorclass ' "$EX_LEASE" 2>/dev/null || echo '')"
	case_obs "run=$CASE_RUN" "phase=lease_extras" \
		"lease_line=$EX_LINE" "agent_info=$EX_AGENT" "vendorclass=$EX_VENDOR"
	case_check_match "r$CASE_RUN.L8_lease_written" '10\.72\.0\.' "$EX_LINE"
	case_check_match "r$CASE_RUN.L8_agent_info_persisted" '^agent-info 10\.72\.0\.' "$EX_AGENT"
	case_check_match "r$CASE_RUN.L8_vendorclass_persisted" '^vendorclass 10\.72\.0\.' "$EX_VENDOR"
	case_check_match "r$CASE_RUN.L8_agent_info_hex" '01:04:ca:fe:ba:be' "$EX_AGENT"

	topo_cleanup
	_TOPO_NETNS=(); _TOPO_PID=()
	sleep 0.2
done

case_end
