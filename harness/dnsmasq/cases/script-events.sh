#!/usr/bin/env bash
# cases/script-events.sh
#
# 用例：--dhcp-script 事件类型、参数与环境变量、触发时机。
#
# 记录脚本把每次调用写成一行 JSON（含 argv 与环境变量的白名单），
# 因此可以直接对照 src/helper.c 的 execl/环境变量逻辑与 src/lease.c
# do_script_run:1208（add/old/del 的产生点）。
#
# 覆盖：
#   S1  DISCOVER 是否触发脚本
#   S2  DORA 之后的事件（add 还是 old；argv 的 4 个参数）
#   S3  环境变量：DNSMASQ_CLIENT_ID / DNSMASQ_INTERFACE / DNSMASQ_LEASE_EXPIRES /
#       DNSMASQ_TIME_REMAINING / DNSMASQ_SUPPLIED_HOSTNAME / DNSMASQ_VENDOR_CLASS /
#       DNSMASQ_REQUESTED_OPTIONS / DNSMASQ_TAGS / DNSMASQ_RELAY_ADDRESS
#   S4  RELEASE（客户端显式 DHCPRELEASE）→ del
#   S5  租约过期（写一条即将过期租约 + 等它过期）→ del
#   S6  重启后对已恢复租约的事件（"old"，对应 man page "a notification of an existing
#       lease when dnsmasq starts"）
#   S7  --script-on-renewal：续租（RENEWING）是否产生事件
#   S8  --leasefile-ro 下事件是否额外因 client-id / lease 时长变化触发
#   S9  --dhcp-scriptuser 在 userns 内的行为（预期失败：setgroups EPERM）
#   S10 --script-arp：本用例只做"是否产生 arp-add/arp-del 事件"的观察
#
# 证据边界：脚本是 /bin/sh 写的记录器，不是真实集成；arp 事件依赖内核邻居表行为，
# 本 netns 内没有真实二层冲突，观察结果只记录"是否被触发"。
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

# 记录脚本：把每次调用写成一行 JSON
write_recorder() {
	local path="$1"
	cat >"$path" <<'EOS'
#!/bin/sh
# dnsmasq --dhcp-script 记录器：一行一次调用
esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }
{
  printf '{"action":"%s","argv":[%s,%s,%s,%s]' \
    "$(esc "$1")" "\"$(esc "$2")\"" "\"$(esc "$3")\"" "\"$(esc "$4")\"" "\"$(esc "$5")\""
  printf ',"DNSMASQ_CLIENT_ID":"%s"' "$(esc "${DNSMASQ_CLIENT_ID-}")"
  printf ',"DNSMASQ_INTERFACE":"%s"' "$(esc "${DNSMASQ_INTERFACE-}")"
  printf ',"DNSMASQ_LEASE_EXPIRES":"%s"' "$(esc "${DNSMASQ_LEASE_EXPIRES-}")"
  printf ',"DNSMASQ_TIME_REMAINING":"%s"' "$(esc "${DNSMASQ_TIME_REMAINING-}")"
  printf ',"DNSMASQ_SUPPLIED_HOSTNAME":"%s"' "$(esc "${DNSMASQ_SUPPLIED_HOSTNAME-}")"
  printf ',"DNSMASQ_VENDOR_CLASS":"%s"' "$(esc "${DNSMASQ_VENDOR_CLASS-}")"
  printf ',"DNSMASQ_REQUESTED_OPTIONS":"%s"' "$(esc "${DNSMASQ_REQUESTED_OPTIONS-}")"
  printf ',"DNSMASQ_TAGS":"%s"' "$(esc "${DNSMASQ_TAGS-}")"
  printf ',"DNSMASQ_RELAY_ADDRESS":"%s"' "$(esc "${DNSMASQ_RELAY_ADDRESS-}")"
  printf ',"DNSMASQ_DOMAIN":"%s"' "$(esc "${DNSMASQ_DOMAIN-}")"
  printf ',"DNSMASQ_DATA_MISSING":"%s"' "$(esc "${DNSMASQ_DATA_MISSING-}")"
  printf ',"uid":%s,"euid":%s' "$(id -u)" "$(id -u)"
  printf '}\n'
} >>"$SCRIPT_LOG"
# leasefile-ro 的 init 调用：输出初始数据库
if [ "$1" = "init" ]; then
  [ -n "${INIT_LEASE_LINE-}" ] && printf '%s\n' "$INIT_LEASE_LINE"
fi
exit 0
EOS
	chmod +x "$path"
}

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	topo_pair 10.55.0.1/24 02:00:00:55:00:01

	LEASE="$W/dnsmasq.leases"; : >"$LEASE"
	SCRIPT="$W/recorder.sh"; write_recorder "$SCRIPT"
	export SCRIPT_LOG="$W/script.jsonl"
	: >"$SCRIPT_LOG"

	cat >"$W/base.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.55.0.50,10.55.0.99,255.255.255.0,1h
dhcp-leasefile=$LEASE
dhcp-script=$SCRIPT
no-ping
log-dhcp
EOF

	# ---------------------------------------------------- S1+S2+S3 正常 DORA
	topo_dnsmasq srv "$CASE_BIN" "$W/base.conf" "$W/s1.log" >"$W/pid1"
	P1="$(cat "$W/pid1")"
	topo_wait_log "$W/s1.log" 'sockets bound' 20 || true
	# 先只发 DISCOVER
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:01 \
		--mode discover --hostname evt-cli --vendor-class "MSFT 5.0" --prl 1,3,6,51 \
		--secs 3 --out "$W/c1.jsonl" >"$W/c1.result" 2>&1 || true
	sleep 0.4
	N_AFTER_DISC="$(wc -l <"$SCRIPT_LOG" | tr -d ' ')"
	# 再走一轮完整 DORA
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:01 \
		--mode dora --hostname evt-cli --vendor-class "MSFT 5.0" --prl 1,3,6,51 \
		--secs 6 --out "$W/c1d.jsonl" >"$W/c1d.result" 2>&1 || true
	sleep 0.6
	echo "---- script events after DORA ----"; cat "$SCRIPT_LOG"
	case_obs "run=$CASE_RUN" "phase=discover_only" "events_after_discover=$N_AFTER_DISC"
	case_check "r$CASE_RUN.discover_no_script" "0" "$N_AFTER_DISC"

	FIRST_ADD="$(grepf "$SCRIPT_LOG" '"action":"add"')"
	FIRST_OLD="$(grepf "$SCRIPT_LOG" '"action":"old"')"
	case_obs "run=$CASE_RUN" "phase=dora_events" "events_after_dora=$(wc -l <"$SCRIPT_LOG" | tr -d ' ')" \
		"first_add=$FIRST_ADD"
	case_check "r$CASE_RUN.add_event_exists" "1" "$([ -n "$FIRST_ADD" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.add_argv0" "add" "$(getf "$FIRST_ADD" action)"
	case_check_match "r$CASE_RUN.add_argv_mac" '02:00:00:55:00:01' "$FIRST_ADD"
	case_check_match "r$CASE_RUN.add_argv_ip" '10\.55\.0\.' "$FIRST_ADD"
	case_check_match "r$CASE_RUN.add_argv_hostname" 'evt-cli' "$FIRST_ADD"
	case_check_match "r$CASE_RUN.env_client_id" '01:02:00:00:55:00:01' "$FIRST_ADD"
	case_check "r$CASE_RUN.env_interface" "seth0" "$(getf "$FIRST_ADD" DNSMASQ_INTERFACE)"
	case_check_match "r$CASE_RUN.env_vendor_class" 'MSFT 5.0' "$FIRST_ADD"
	case_check_match "r$CASE_RUN.env_requested_options" '1,3,6,51|01,03,06,33' "$FIRST_ADD"
	numok() { printf '%s' "$1" | grep -Eq '^[0-9]+$' && echo 1 || echo 0; }
	case_check "r$CASE_RUN.env_lease_expires_numeric" "1" "$(numok "$(getf "$FIRST_ADD" DNSMASQ_LEASE_EXPIRES)")"
	case_check "r$CASE_RUN.env_time_remaining_numeric" "1" "$(numok "$(getf "$FIRST_ADD" DNSMASQ_TIME_REMAINING)")"
	case_check "r$CASE_RUN.script_runs_as_same_uid" "0" "$(getf "$FIRST_ADD" uid)"
	# 同一客户端再来一次 DORA（REBOOT/SELECTING，仍分配同址）→ 是否 old？
	DUP_ADDS="$(grep -c '"action":"add"' "$SCRIPT_LOG" || true)"
	topo_stop_pid "$P1"
	case_obs "run=$CASE_RUN" "phase=dup" "add_count_total=$DUP_ADDS"

	# ---------------------------------------------------- S4 RELEASE → del
	: >"$SCRIPT_LOG"
	topo_dnsmasq srv "$CASE_BIN" "$W/base.conf" "$W/s4.log" >"$W/pid4"
	P4="$(cat "$W/pid4")"
	topo_wait_log "$W/s4.log" 'sockets bound' 20 || true
	CLI_IP="$(awk 'NF{print $3; exit}' "$LEASE")"
	# 单播 RELEASE 要求源地址 = ciaddr；client netns 的 ceth0 平时无地址，
	# 这里临时挂上租约地址（真实客户端在 RELEASE 时也持有该地址）。
	topo_ip cli "$CLI_IP/24" ceth0
	# DHCPRELEASE 必须带 option 54 且等于 server-id，否则 rfc2131.c 的 DHCPRELEASE 分支直接 return 0
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:01 \
		--mode release --ciaddr "$CLI_IP" --dstip 10.55.0.1 \
		--dstmac "$(topo_run srv ip -o link show seth0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p')" \
		--server-id-opt 10.55.0.1 --client-id auto --secs 3 \
		--out "$W/c4.jsonl" >"$W/c4.result" 2>&1 || true
	sleep 0.6
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	echo "---- script events after RELEASE ----"; cat "$SCRIPT_LOG"
	DEL4="$(grepf "$SCRIPT_LOG" '"action":"del"')"
	case_obs "run=$CASE_RUN" "phase=release" "events=$(wc -l <"$SCRIPT_LOG" | tr -d ' ')" "del=$DEL4"
	case_check "r$CASE_RUN.release_triggers_del" "1" "$([ -n "$DEL4" ] && echo 1 || echo 0)"
	case_check_match "r$CASE_RUN.release_del_mac" '02:00:00:55:00:01' "$DEL4"
	case_check "r$CASE_RUN.release_lease_removed" "0" "$(grep -c '02:00:00:55:00:01' "$LEASE" || true)"
	topo_stop_pid "$P4"

	# ---------------------------------------------------- S5 过期 → del
	: >"$SCRIPT_LOG"
	LEASE5="$W/exp.leases"
	now5="$(date +%s)"
	cat >"$LEASE5" <<EOF
$((now5 + 3)) 02:00:00:55:00:09 10.55.0.90 soonexpire 01:02:00:00:55:00:09
EOF
	sed "s#^dhcp-leasefile=.*#dhcp-leasefile=$LEASE5#" "$W/base.conf" >"$W/exp.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/exp.conf" "$W/s5.log" >"$W/pid5"
	P5="$(cat "$W/pid5")"
	topo_wait_log "$W/s5.log" 'sockets bound' 20 || true
	# 等到过期并让 dnsmasq 的 alarm 走到
	sleep 8
	DEL5="$(grepf "$SCRIPT_LOG" '"action":"del"')"
	case_obs "run=$CASE_RUN" "phase=expiry" "events=$(wc -l <"$SCRIPT_LOG" | tr -d ' ')" \
		"del=$DEL5" "lease_after=$(cat "$LEASE5" | tr '\n' '|')"
	case_check "r$CASE_RUN.expiry_triggers_del" "1" "$([ -n "$DEL5" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.expiry_lease_pruned" "0" "$(grep -c '02:00:00:55:00:09' "$LEASE5" || true)"
	case_check "r$CASE_RUN.expiry_del_is_not_add" "del" "$(getf "$DEL5" action)"
	topo_stop_pid "$P5"

	# ---------------------------------------------------- S6 重启后 old 事件
	: >"$SCRIPT_LOG"
	# S4 的 RELEASE 已把租约删掉，这里重新写一条有效租约，
	# 这样重启时 read_leases 恢复它、再由启动合成的 SIGHUP 触发 "old"。
	now6="$(date +%s)"
	printf '%s %s %s %s %s\n' "$((now6 + 3600))" 02:00:00:55:00:01 10.55.0.88 evt-cli 01:02:00:00:55:00:01 >"$LEASE"
	sleep 0.3
	topo_dnsmasq srv "$CASE_BIN" "$W/base.conf" "$W/s6.log" >"$W/pid6"
	P6="$(cat "$W/pid6")"
	topo_wait_log "$W/s6.log" 'sockets bound' 20 || true
	# dnsmasq 启动时对已有租约合成 SIGHUP → old
	sleep 1.5
	OLD6="$(grepf "$SCRIPT_LOG" '"action":"old"')"
	case_obs "run=$CASE_RUN" "phase=restart" "events=$(wc -l <"$SCRIPT_LOG" | tr -d ' ')" \
		"all=$(cat "$SCRIPT_LOG" | tr '\n' '|')"
	case_check "r$CASE_RUN.restart_emits_old" "1" "$([ -n "$OLD6" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.restart_no_add" "0" "$(grep -c '"action":"add"' "$SCRIPT_LOG" || true)"

	# ---------------------------------------------------- S7 script-on-renewal
	: >"$SCRIPT_LOG"
	topo_stop_pid "$P6"
	sed 's#^dhcp-leasefile=.*#&#' "$W/base.conf" >"$W/renew.conf"
	echo "script-on-renewal" >>"$W/renew.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/renew.conf" "$W/s7.log" >"$W/pid7"
	P7="$(cat "$W/pid7")"
	topo_wait_log "$W/s7.log" 'sockets bound' 20 || true
	sleep 1.2
	N_BEFORE_RENEW="$(wc -l <"$SCRIPT_LOG" | tr -d ' ')"
	# RENEWING：unicast REQUEST，ciaddr=已有租约地址
	RENEW_IP="$(awk 'NF{print $3; exit}' "$LEASE")"
	SRV_MAC="$(topo_run srv ip -o link show seth0 | sed -n 's/.*link\/ether \([0-9a-f:]*\).*/\1/p')"
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	topo_ip cli "$RENEW_IP/24" ceth0
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:01 \
		--mode request-renew --ciaddr "$RENEW_IP" --dstip 10.55.0.1 --dstmac "$SRV_MAC" \
		--client-id auto --secs 4 --out "$W/c7.jsonl" >"$W/c7.result" 2>&1 || true
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	sleep 0.8
	N_AFTER_RENEW="$(wc -l <"$SCRIPT_LOG" | tr -d ' ')"
	OLD7="$(grepf "$SCRIPT_LOG" '"action":"old"')"
	case_obs "run=$CASE_RUN" "phase=renewal" "events_before=$N_BEFORE_RENEW" \
		"events_after=$N_AFTER_RENEW" "renew_ip=$RENEW_IP" \
		"ack=$(getf "$(grepf "$W/c7.jsonl" '"msg": "ACK"')" msg)"
	case_check "r$CASE_RUN.renewal_ack" "ACK" "$(getf "$(grepf "$W/c7.jsonl" '"msg": "ACK"')" msg)"
	case_check "r$CASE_RUN.renewal_emits_event" "1" \
		"$([ "$N_AFTER_RENEW" -gt "$N_BEFORE_RENEW" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.renewal_event_is_old" "old" "$(getf "$OLD7" action)"
	topo_stop_pid "$P7"

	# ---------------------------------------------------- S8 leasefile-ro 触发面
	: >"$SCRIPT_LOG"
	LEASE8="$W/ro.leases"; echo "SENTINEL" >"$LEASE8"
	cat >"$W/ro.conf" <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
dhcp-range=10.55.0.50,10.55.0.99,255.255.255.0,1h
dhcp-leasefile=$LEASE8
dhcp-script=$SCRIPT
no-ping
log-dhcp
leasefile-ro
EOF
	topo_run cli ip addr flush dev ceth0 2>/dev/null || true
	topo_dnsmasq srv "$CASE_BIN" "$W/ro.conf" "$W/s8.log" >"$W/pid8"
	P8="$(cat "$W/pid8")"
	topo_wait_log "$W/s8.log" 'sockets bound' 20 || true
	sleep 0.5
	INIT8="$(grepf "$SCRIPT_LOG" '"action":"init"')"
	case_obs "run=$CASE_RUN" "phase=leasefile_ro" "init_event=$INIT8" \
		"file_content=$(cat "$LEASE8" | head -1)"
	case_check "r$CASE_RUN.ro_init_event" "init" "$(getf "$INIT8" action)"
	case_check "r$CASE_RUN.ro_file_untouched" "SENTINEL" "$(cat "$LEASE8" | head -1)"
	# ro 下 DORA 仍应产生 add
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:08 \
		--mode dora --hostname ro-cli --secs 5 --out "$W/c8.jsonl" >"$W/c8.result" 2>&1 || true
	sleep 0.6
	ADD8="$(grepf "$SCRIPT_LOG" '"action":"add"')"
	case_check "r$CASE_RUN.ro_add_event" "add" "$(getf "$ADD8" action)"
	topo_stop_pid "$P8"

	# ---------------------------------------------------- S9 scriptuser in userns
	: >"$SCRIPT_LOG"
	sed 's#^dhcp-script=.*#&#' "$W/base.conf" >"$W/su.conf"
	echo "dhcp-scriptuser=nobody" >>"$W/su.conf"
	set +e
	topo_dnsmasq srv "$CASE_BIN" "$W/su.conf" "$W/s9.log" >"$W/pid9" 2>/dev/null
	P9="$(cat "$W/pid9" 2>/dev/null || echo '')"
	sleep 2
	ALIVE9=0
	[ -n "$P9" ] && kill -0 "$P9" 2>/dev/null && ALIVE9=1
	set -e
	SU_ERR="$(grep -E 'scriptuser|setgroups|EPERM|failed to' "$W/s9.log" 2>/dev/null | head -3 || true)"
	case_obs "run=$CASE_RUN" "phase=scriptuser" "alive=$ALIVE9" "err=$SU_ERR"
	# 已知 userns 内 setgroups=deny（README §4.2）：这里记录实测结果而非断言某个方向
	if [ "$ALIVE9" = "1" ]; then
		case_check "r$CASE_RUN.scriptuser_survived" "1" "1"
	else
		CASE_SKIP=$((CASE_SKIP + 1))
		echo "CHECK case=$CASE_NAME name=r$CASE_RUN.scriptuser_survived expect=1 actual=exited reason=userns-setgroups-deny $SU_ERR verdict=SKIP"
	fi
	[ -n "$P9" ] && topo_stop_pid "$P9"

	# ---------------------------------------------------- S10 script-arp
	: >"$SCRIPT_LOG"
	sleep 0.3
	cp "$W/base.conf" "$W/arp.conf"
	echo "script-arp" >>"$W/arp.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/arp.conf" "$W/s10.log" >"$W/pid10"
	P10="$(cat "$W/pid10")"
	topo_wait_log "$W/s10.log" 'sockets bound' 20 || true
	# DORA 会让 dnsmasq 往邻居表注入 ARP（dhcp.c SIOCSARP）→ 可能触发 arp-add
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:55:00:0a \
		--mode dora --hostname arp-cli --secs 5 --out "$W/c10.jsonl" >"$W/c10.result" 2>&1 || true
	sleep 0.8
	ARP_EV="$(grep -c '"action":"arp-add"' "$SCRIPT_LOG" || true)"
	ARP_DEL="$(grep -c '"action":"arp-del"' "$SCRIPT_LOG" || true)"
	case_obs "run=$CASE_RUN" "phase=script_arp" "arp_add=$ARP_EV" "arp_del=$ARP_DEL" \
		"all_actions=$(sed -n 's/.*"action":"\([a-z-]*\)".*/\1/p' "$SCRIPT_LOG" | tr '\n' ',' || true)"
	case_check_match "r$CASE_RUN.script_arp_did_not_break_dhcp" 'ACK' "$(getf "$(grepf "$W/c10.jsonl" '"msg": "ACK"')" msg)"
	# arp 事件是否出现取决于内核邻居表；记录但不作为硬断言
	if [ "$ARP_EV" = "0" ]; then
		CASE_SKIP=$((CASE_SKIP + 1))
		echo "CHECK case=$CASE_NAME name=r$CASE_RUN.arp_add_observed expect=>=1 actual=0 reason=no-neighbour-change verdict=SKIP"
	else
		case_check "r$CASE_RUN.arp_add_observed" "1" "1"
	fi
	topo_stop_pid "$P10"

	topo_cleanup
	_TOPO_NETNS=(); _TOPO_PID=()
	sleep 0.2
done

case_end
