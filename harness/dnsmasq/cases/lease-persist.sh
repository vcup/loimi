#!/usr/bin/env bash
# cases/lease-persist.sh
#
# 用例：租约文件持久化与恢复。
#
#   1. 正常 DORA 后租约落盘格式（对照 src/lease.c lease_update_file:278）
#   2. SIGTERM 杀进程再启动 → 同一客户端 DISCOVER 是否拿到同一地址（lease_init:166 → read_leases）
#   3. 预写一条租约文件（人工构造，含 hostname 与 client-id）→ 重启后是否被读取、
#      是否被 DHCPREQUEST(INIT-REBOOT) 认可
#   4. --leasefile-ro（不带 --dhcp-script）→ 是否完全不落盘、重启后是否全丢
#   5. --leasefile-ro + --dhcp-script "init" 协议：dnsmasq 启动时用脚本输出喂数据库
#   6. --dhcp-lease-max=N 达上限时新客户端的结果（DISCOVER 有无 OFFER）
#   7. 租约过期：写入一条已过期租约 + 一条未过期租约，重启后过期的是否被 prune（lease_prune:613）
#   8. DEFLEASE：不指定 lease time 时 OFFER 的 51 值（源码 DEFLEASE=3600）
#
# 全部是两 netns 拓扑（client / server），不涉及 relay。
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
# 从 jsonl 里筛某个字段的行
grepf() { grep -- "$2" "$1" 2>/dev/null | head -1 || true; }

# 起 server，跑一轮 DORA，停 server。参数：<workdir> <conf> <mac> <server_log> <client_out>
cycle() {
	local W="$1" conf="$2" mac="$3" slog="$4" cout="$5"
	topo_dnsmasq srv "$CASE_BIN" "$conf" "$slog" >"$W/pid" 2>/dev/null
	local pid; pid="$(cat "$W/pid")"
	topo_wait_log "$slog" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac "$mac" \
		--mode dora --hostname "$6" --secs 6 --out "$cout" >"$W/client.result" 2>&1 || true
	topo_stop_pid "$pid"
}

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	topo_pair 10.44.0.1/24 02:00:00:44:00:01

	LEASE="$W/dnsmasq.leases"
	: >"$LEASE"
	cat >"$W/base.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.44.0.50,10.44.0.99,255.255.255.0,2h
dhcp-leasefile=$LEASE
no-ping
log-dhcp
EOF

	# ---------------------------------------------------------- 1+2 落盘与重启恢复
	cycle "$W" "$W/base.conf" 02:00:00:44:00:01 "$W/s1.log" "$W/c1.jsonl" persist-cli
	L1="$(cat "$LEASE" 2>/dev/null || echo '')"
	ADDR1="$(printf '%s\n' "$L1" | awk 'NF{print $3; exit}')"
	IP1="$(getf "$(grepf "$W/c1.jsonl" '"msg": "ACK"')" yiaddr)"
	EXP_FIELD="$(printf '%s\n' "$L1" | awk 'NF{print $1; exit}')"
	case_obs "run=$CASE_RUN" "phase=first_dora" "lease_line=$L1" "ack_yiaddr=$IP1" "expiry_field=$EXP_FIELD"
	case_check "r$CASE_RUN.lease_file_written" "1" "$([ -n "$L1" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.lease_addr_matches_ack" "$IP1" "$ADDR1"
	case_check_match "r$CASE_RUN.lease_expiry_is_epoch" '^17[0-9]{8}$' "$EXP_FIELD"
	case_check_match "r$CASE_RUN.lease_has_clid" ' [0-9a-f]{2}(:[0-9a-f]{2})+$' "$L1"

	# 重启：同一客户端应拿回同一地址（lease_find_by_client 命中已恢复的租约）
	cycle "$W" "$W/base.conf" 02:00:00:44:00:01 "$W/s2.log" "$W/c2.jsonl" persist-cli
	IP2="$(getf "$(grepf "$W/c2.jsonl" '"msg": "OFFER"')" yiaddr)"
	case_obs "run=$CASE_RUN" "phase=after_restart" "offer_yiaddr=$IP2" \
		"log_has_restart=$(grep -c 'started, version' "$W/s2.log" || true)"
	case_check "r$CASE_RUN.restart_same_address" "$IP1" "$IP2"
	# 重启后 dnsmasq 应发出 "old" 事件而不是 "add"；无 script 时只能看日志侧
	case_check "r$CASE_RUN.restart_parse_errors" "0" \
		"$(grep -c 'failed to parse lease database' "$W/s2.log" || true)"

	# ---------------------------------------------------------- 3 预写租约
	LEASE3="$W/pre.leases"
	now="$(date +%s)"
	cat >"$LEASE3" <<EOF
$((now + 3600)) 02:00:00:44:00:aa 10.44.0.77 handed 01:02:00:00:44:00:aa
$((now + 3600)) 02:00:00:44:00:bb 10.44.0.78 prehost
EOF
	sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$LEASE3#" "$W/base.conf" >"$W/pre.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/pre.conf" "$W/s3.log" >"$W/pid3"
	P3="$(cat "$W/pid3")"
	topo_wait_log "$W/s3.log" 'sockets bound' 20 || true
	# 用 INIT-REBOOT 探测 10.44.0.77 是否被认可
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:aa \
		--mode request-init-reboot --requested-ip 10.44.0.77 --client-id auto \
		--secs 6 --out "$W/c3.jsonl" >"$W/c3.result" 2>&1 || true
	R3="$(grepf "$W/c3.jsonl" '"msg": "ACK"')"
	[ -n "$R3" ] || R3="$(grepf "$W/c3.jsonl" '"msg": "NAK"')"
	topo_stop_pid "$P3"
	case_obs "run=$CASE_RUN" "phase=prewritten_lease" "reply=$(getf "$R3" msg)" \
		"yiaddr=$(getf "$R3" yiaddr)" "requested=10.44.0.77"
	case_check "r$CASE_RUN.prewritten_lease_honoured" "ACK" "$(getf "$R3" msg)"
	case_check "r$CASE_RUN.prewritten_lease_addr" "10.44.0.77" "$(getf "$R3" yiaddr)"

	# ---------------------------------------------------------- 4 leasefile-ro 无 script
	LEASE4="$W/ro.leases"
	echo "SENTINEL_SHOULD_NOT_CHANGE" >"$LEASE4"
	sed -e "s#^dhcp-leasefile=.*#dhcp-leasefile=$LEASE4#" "$W/base.conf" >"$W/ro.conf"
	echo "leasefile-ro" >>"$W/ro.conf"
	cycle "$W" "$W/ro.conf" 02:00:00:44:00:02 "$W/s4.log" "$W/c4.jsonl" ro-cli
	L4="$(cat "$LEASE4" 2>/dev/null || echo '')"
	ACK4="$(getf "$(grepf "$W/c4.jsonl" '"msg": "ACK"')" yiaddr)"
	case_obs "run=$CASE_RUN" "phase=leasefile_ro_no_script" "ack_yiaddr=$ACK4" "file_content=$L4"
	case_check "r$CASE_RUN.ro_still_serves" "ACK" "$(getf "$(grepf "$W/c4.jsonl" '"msg": "ACK"')" msg)"
	case_check "r$CASE_RUN.ro_file_untouched" "SENTINEL_SHOULD_NOT_CHANGE" "$(printf '%s' "$L4" | head -1)"

	# ---------------------------------------------------------- 5 leasefile-ro + script init
	LEASE5="$W/ro2.leases"
	echo "SENTINEL2" >"$LEASE5"
	cat >"$W/init-script.sh" <<'EOS'
#!/bin/sh
# dnsmasq --leasefile-ro 的 lease-change 脚本：init 时输出初始数据库
case "$1" in
  init)
    echo "# dnsmasq lease-init from script" >&2
    echo "$(( $(date +%s) + 7200 )) 02:00:00:44:00:cc 10.44.0.88 fromscript 01:02:00:00:44:00:cc"
    ;;
  add|old|del)
    echo "$1 $2 $3 $4" >>"$DNSMASQ_SCRIPT_LOG"
    ;;
esac
EOS
	chmod +x "$W/init-script.sh"
	sed -e "s#^dhcp-leasefile=.*#dhcp-leasefile=$LEASE5#" "$W/base.conf" >"$W/ro2.conf"
	cat >>"$W/ro2.conf" <<EOF
leasefile-ro
dhcp-script=$W/init-script.sh
EOF
	: >"$W/script.log"
	topo_dnsmasq srv "$CASE_BIN" "$W/ro2.conf" "$W/s5.log" >"$W/pid5"
	P5="$(cat "$W/pid5")"
	topo_wait_log "$W/s5.log" 'sockets bound' 20 || true
	sleep 0.3
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:cc \
		--mode request-init-reboot --requested-ip 10.44.0.88 --client-id auto \
		--secs 6 --out "$W/c5.jsonl" >"$W/c5.result" 2>&1 || true
	topo_stop_pid "$P5"
	R5="$(grepf "$W/c5.jsonl" '"msg": "ACK"')"
	[ -n "$R5" ] || R5="$(grepf "$W/c5.jsonl" '"msg": "NAK"')"
	case_obs "run=$CASE_RUN" "phase=ro_with_script_init" "reply=$(getf "$R5" msg)" \
		"yiaddr=$(getf "$R5" yiaddr)" "file_still=$(printf '%s' "$(cat "$LEASE5")" | head -1)"
	case_check "r$CASE_RUN.ro_script_init_honoured" "ACK" "$(getf "$R5" msg)"
	case_check "r$CASE_RUN.ro_script_file_untouched" "SENTINEL2" "$(printf '%s' "$(cat "$LEASE5")" | head -1)"
	case_check_match "r$CASE_RUN.ro_init_script_logged" 'lease-init from script' "$(cat "$W/s5.log")"

	# ---------------------------------------------------------- 6 dhcp-lease-max
	LEASE6="$W/max.leases"
	: >"$LEASE6"
	cat >"$W/max.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.44.0.50,10.44.0.99,255.255.255.0,2h
dhcp-leasefile=$LEASE6
dhcp-lease-max=1
no-ping
log-dhcp
EOF
	topo_dnsmasq srv "$CASE_BIN" "$W/max.conf" "$W/s6.log" >"$W/pid6"
	P6="$(cat "$W/pid6")"
	topo_wait_log "$W/s6.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:11 \
		--mode dora --hostname max-a --secs 5 --out "$W/c6a.jsonl" >"$W/c6a.result" 2>&1 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:12 \
		--mode dora --hostname max-b --secs 5 --out "$W/c6b.jsonl" >"$W/c6b.result" 2>&1 || true
	topo_stop_pid "$P6"
	A6="$(grepf "$W/c6a.jsonl" '"msg": "ACK"')"
	B6O="$(grepf "$W/c6b.jsonl" '"msg": "OFFER"')"
	B6N="$(grepf "$W/c6b.jsonl" '"msg": "NAK"')"
	case_obs "run=$CASE_RUN" "phase=lease_max_1" "first=$(getf "$A6" msg)" \
		"second_offer=$(getf "$B6O" msg)" "second_nak=$(getf "$B6N" msg)" \
		"second_nak_text=$(getf "$B6N" message)" "leases=$(wc -l <"$LEASE6" | tr -d ' ')"
	case_check "r$CASE_RUN.max_first_served" "ACK" "$(getf "$A6" msg)"
	# 实测：lease-max 耗尽时 OFFER 照发，REQUEST 阶段才 NAK（NO leases left）。
	# 因为地址只在 REQUEST/lease4_allocate 时真正占用，DISCOVER 只算候选。
	case_check "r$CASE_RUN.max_second_still_offered" "OFFER" "$(getf "$B6O" msg)"
	case_check "r$CASE_RUN.max_second_nak" "NAK" "$(getf "$B6N" msg)"
	case_check_match "r$CASE_RUN.max_nak_reason" 'no leases left' "$(getf "$B6N" message)"
	case_check "r$CASE_RUN.max_lease_file_count" "1" "$(wc -l <"$LEASE6" | tr -d ' ')"

	# ---------------------------------------------------------- 7 过期 prune + DEFLEASE
	LEASE7="$W/exp.leases"
	now7="$(date +%s)"
	cat >"$LEASE7" <<EOF
$((now7 - 60)) 02:00:00:44:00:21 10.44.0.60 expiredone 01:02:00:00:44:00:21
$((now7 + 3600)) 02:00:00:44:00:22 10.44.0.61 liveone 01:02:00:00:44:00:22
EOF
	sed -e "s#^dhcp-leasefile=.*#dhcp-leasefile=$LEASE7#" "$W/base.conf" >"$W/exp.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/exp.conf" "$W/s7.log" >"$W/pid7"
	P7="$(cat "$W/pid7")"
	topo_wait_log "$W/s7.log" 'sockets bound' 20 || true
	sleep 0.5
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:22 \
		--mode request-init-reboot --requested-ip 10.44.0.61 --client-id auto \
		--secs 5 --out "$W/c7.jsonl" >"$W/c7.result" 2>&1 || true
	topo_stop_pid "$P7"
	L7="$(cat "$LEASE7" 2>/dev/null || echo '')"
	R7="$(grepf "$W/c7.jsonl" '"msg": "ACK"')"
	[ -n "$R7" ] || R7="$(grepf "$W/c7.jsonl" '"msg": "NAK"')"
	case_obs "run=$CASE_RUN" "phase=expiry_prune" "reply=$(getf "$R7" msg)" \
		"live_lease_still_present=$(printf '%s' "$L7" | grep -c '10.44.0.61' || true)" \
		"expired_lease_present=$(printf '%s' "$L7" | grep -c '10.44.0.60' || true)"
	case_check "r$CASE_RUN.expired_pruned" "0" "$(printf '%s' "$L7" | grep -c '10.44.0.60' || true)"
	case_check "r$CASE_RUN.live_kept" "1" "$(printf '%s' "$L7" | grep -c '10.44.0.61' || true)"
	case_check "r$CASE_RUN.live_lease_ack" "ACK" "$(getf "$R7" msg)"

	# DEFLEASE：range 不带 lease time 时的默认值
	LEASE8="$W/defl.leases"
	: >"$LEASE8"
	cat >"$W/defl.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.44.0.50,10.44.0.99,255.255.255.0
dhcp-leasefile=$LEASE8
no-ping
log-dhcp
EOF
	topo_dnsmasq srv "$CASE_BIN" "$W/defl.conf" "$W/s8.log" >"$W/pid8"
	P8="$(cat "$W/pid8")"
	topo_wait_log "$W/s8.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:31 \
		--mode discover --secs 5 --out "$W/c8.jsonl" >"$W/c8.result" 2>&1 || true
	topo_stop_pid "$P8"
	LT8="$(getf "$(grepf "$W/c8.jsonl" '"msg": "OFFER"')" lease_time)"
	case_obs "run=$CASE_RUN" "phase=default_lease_time" "offer_lease_time=$LT8"
	case_check "r$CASE_RUN.deflease_1h" "3600" "$LT8"

	# ---------------------------------------------------------- 9 dhcp-ttl 与租约名
	# --dhcp-ttl 只影响由租约派生的 DNS 应答 TTL（man page）。
	# 这里启用 DNS（不设 port=0），拿到租约后查询 <hostname>.<domain> 的 A 记录 TTL。
	LEASE9="$W/ttl.leases"; : >"$LEASE9"
	cat >"$W/ttl.conf" <<EOF
interface=seth0
bind-interfaces
no-resolv
no-hosts
dhcp-range=10.44.0.50,10.44.0.99,255.255.255.0,1h
dhcp-leasefile=$LEASE9
no-ping
log-dhcp
dhcp-ttl=42
domain=lab
EOF
	topo_dnsmasq srv "$CASE_BIN" "$W/ttl.conf" "$W/s9.log" >"$W/pid9"
	P9="$(cat "$W/pid9")"
	topo_wait_log "$W/s9.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:44:00:41 \
		--mode dora --hostname ttlcli --secs 6 --out "$W/c9.jsonl" >"$W/c9.result" 2>&1 || true
	TTL_ADDR="$(getf "$(grepf "$W/c9.jsonl" '"msg": "ACK"')" yiaddr)"
	# DNS 查询需要一个可用源地址：临时把租约地址挂到客户端接口
	[ "$TTL_ADDR" != "-" ] && topo_ip cli "$TTL_ADDR/24" ceth0
	TTL_OUT="$(topo_run cli python3 "$SELF_DIR/lease-ttl-query.py" 10.44.0.1 ttlcli.lab 2>&1 || true)"
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	topo_stop_pid "$P9"
	TTL_VAL="$(printf '%s' "$TTL_OUT" | sed -n 's/^TTL=\([0-9-]*\).*/\1/p')"
	case_obs "run=$CASE_RUN" "phase=dhcp_ttl_dns" "answer=$TTL_OUT" "ttl=$TTL_VAL" \
		"lease_addr=$TTL_ADDR"
	case_check "r$CASE_RUN.dhcp_ttl_applied" "42" "$TTL_VAL"
	case_check_match "r$CASE_RUN.lease_name_resolves" '10\.44\.0\.' "$TTL_OUT"

	topo_cleanup
	_TOPO_NETNS=(); _TOPO_PID=()
	sleep 0.2
done

case_end
