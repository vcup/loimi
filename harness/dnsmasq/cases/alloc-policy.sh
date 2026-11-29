#!/usr/bin/env bash
# cases/alloc-policy.sh
#
# 用例：地址分配策略与静态登记/过滤的可观察报文差异。
#
# 每一项只记录"这一份二进制在这个 netns 里产生的报文差异"，不判定 RFC 合规。
#
# A1  --dhcp-sequential-ip：同一 MAC 序列在两个地址池上分配的地址是否从低到高
#     （默认模式是 MAC 哈希散布；sequential 从最低可用地址开始）
# A2  --dhcp-authoritative：INIT-REBOOT 一个服务端没有租约的地址
#     → 非 authoritative 无应答；authoritative 应有应答（ACK 或 NAK）
# A3  --dhcp-broadcast：不带 broadcast flag 的客户端是否仍收到广播回复
# A4  --dhcp-reply-delay=2：OFFER 的到达时间是否被推后约 2s
# A5  --dhcp-no-override：--dhcp-boot 的 sname/file 是落在 BOOTP 头字段
#     还是转成 option 66/67（客户端 PRL 里带 66/67）
# A6  --dhcp-host 三种匹配：MAC / client-id / hostname 各自能否钉住地址
# A7  --dhcp-ignore：tag 命中时是否完全不应答
# A8  --dhcp-ignore-names：客户端给的 hostname 是否被丢弃（不再作为 argv 的 hostname）
# A9  --dhcp-ignore-clid：同 MAC 不同 client-id 是否被视为同一主机
# A10 shared-network：两个地址池属同一 shared-network 时，同一客户端是否能在两者间取址
#
# --no-ping 的 0.000s vs 3.004s 已在既有 W 中给出，本用例不重跑，只在 A4 中作为
# 已知基线引用（reply-delay 的绝对时延会被 ping 等待叠加）。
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

# 在已建好的 pair 上起 server、跑一次指定模式的 client、停 server
# run_once <workdir> <conf> <tag> <client args...>
run_once() {
	local W="$1" conf="$2" tag="$3"
	shift 3
	topo_dnsmasq srv "$CASE_BIN" "$conf" "$W/$tag.srv.log" >"$W/$tag.pid"
	local pid; pid="$(cat "$W/$tag.pid")"
	topo_wait_log "$W/$tag.srv.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --out "$W/$tag.client.jsonl" \
		"$@" >"$W/$tag.client.result" 2>&1 || true
	topo_stop_pid "$pid"
}

common_head() {
	cat <<EOF
port=0
no-resolv
no-hosts
interface=seth0
bind-interfaces
log-dhcp
EOF
}

for CASE_RUN in $(seq 1 "$CASE_REPEAT"); do
	W="$CASE_ART/run$CASE_RUN"
	mkdir -p "$W"
	topo_pair 10.66.0.1/24 02:00:00:66:00:01

	# ---------------------------------------------------------------- A1 sequential
	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/seq.leases"
	  echo "no-ping"
	  echo "dhcp-sequential-ip"
	} >"$W/seq.conf"
	: >"$W/seq.leases"
	topo_dnsmasq srv "$CASE_BIN" "$W/seq.conf" "$W/seq.srv.log" >"$W/seq.pid"
	P="$(cat "$W/seq.pid")"; topo_wait_log "$W/seq.srv.log" 'sockets bound' 20 || true
	for i in 1 2 3; do
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac "02:00:00:66:01:0$i" \
			--mode dora --hostname "seq$i" --secs 5 --out "$W/seq$i.jsonl" \
			>"$W/seq$i.result" 2>&1 || true
	done
	topo_stop_pid "$P"
	SEQ_IPS="$(awk 'NF{print $3}' "$W/seq.leases" | sort -t. -k4,4n | tr '\n' ',' | sed 's/,$//')"
	# 对照：同 MAC 集在默认（哈希）模式下的分配
	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/hash.leases"
	  echo "no-ping"
	} >"$W/hash.conf"
	: >"$W/hash.leases"
	topo_dnsmasq srv "$CASE_BIN" "$W/hash.conf" "$W/hash.srv.log" >"$W/hash.pid"
	P="$(cat "$W/hash.pid")"; topo_wait_log "$W/hash.srv.log" 'sockets bound' 20 || true
	for i in 1 2 3; do
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac "02:00:00:66:01:0$i" \
			--mode dora --hostname "hash$i" --secs 5 --out "$W/hash$i.jsonl" \
			>"$W/hash$i.result" 2>&1 || true
	done
	topo_stop_pid "$P"
	HASH_IPS="$(awk 'NF{print $3}' "$W/hash.leases" | sort -t. -k4,4n | tr '\n' ',' | sed 's/,$//')"
	case_obs "run=$CASE_RUN" "phase=sequential_vs_hash" "sequential=$SEQ_IPS" "hash=$HASH_IPS" \
		"seq_leases=$(wc -l <"$W/seq.leases" | tr -d ' ')"
	case_check "r$CASE_RUN.seq_count" "3" "$(wc -l <"$W/seq.leases" | tr -d ' ')"
	# sequential 连续三个客户端必须等于 .50/.51/.52（起点为池最低地址）
	# 分配顺序从池最低地址起：三个连续 MAC 得到 {.50,.51,.52}
	case_check "r$CASE_RUN.seq_lowest_first" "10.66.0.50" "$(printf '%s' "$SEQ_IPS" | cut -d, -f1)"
	case_check "r$CASE_RUN.seq_is_contiguous" "10.66.0.50,10.66.0.51,10.66.0.52" "$SEQ_IPS"
	# 哈希模式不保证连续（若恰好连续也照实记录，不以"必然不同"作断言）
	case_obs "run=$CASE_RUN" "phase=hash_spread" "hash_contiguous=$([ "$HASH_IPS" = "10.66.0.50,10.66.0.51,10.66.0.52" ] && echo 1 || echo 0)"

	# ---------------------------------------------------------------- A2 authoritative
	: >"$W/auth0.leases"
	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/auth0.leases"
	  echo "no-ping"
	} >"$W/auth0.conf"
	run_once "$W" "$W/auth0.conf" auth0 --mac 02:00:00:66:02:01 \
		--mode request-init-reboot --requested-ip 10.66.0.77 --client-id auto --secs 4
	: >"$W/auth1.leases"
	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/auth1.leases"
	  echo "no-ping"
	  echo "dhcp-authoritative"
	} >"$W/auth1.conf"
	run_once "$W" "$W/auth1.conf" auth1 --mac 02:00:00:66:02:01 \
		--mode request-init-reboot --requested-ip 10.66.0.77 --client-id auto --secs 4
	A0_ACK="$(grepf "$W/auth0.client.jsonl" '"msg": "ACK"')"
	A0_NAK="$(grepf "$W/auth0.client.jsonl" '"msg": "NAK"')"
	A1_ACK="$(grepf "$W/auth1.client.jsonl" '"msg": "ACK"')"
	A1_NAK="$(grepf "$W/auth1.client.jsonl" '"msg": "NAK"')"
	case_obs "run=$CASE_RUN" "phase=authoritative" \
		"non_auth_ack=$([ -n "$A0_ACK" ] && echo 1 || echo 0)" \
		"non_auth_nak=$([ -n "$A0_NAK" ] && echo 1 || echo 0)" \
		"auth_ack=$([ -n "$A1_ACK" ] && echo 1 || echo 0)" \
		"auth_nak=$([ -n "$A1_NAK" ] && echo 1 || echo 0)" \
		"auth_ack_addr=$(getf "$A1_ACK" yiaddr)"
	case_check "r$CASE_RUN.non_auth_silent_on_init_reboot" "1" \
		"$([ -z "$A0_ACK" ] && [ -z "$A0_NAK" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.auth_responds_init_reboot" "1" \
		"$([ -n "$A1_ACK" ] || [ -n "$A1_NAK" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.auth_ack_requested_addr" "10.66.0.77" "$(getf "$A1_ACK" yiaddr)"

	# ---------------------------------------------------------------- A3 dhcp-broadcast
	# 客户端不带 broadcast flag（flags=0），dst MAC 仍是广播
	: >"$W/bc0.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/bc0.leases"; echo "no-ping"; } >"$W/bc0.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/bc0.conf" "$W/bc0.srv.log" >"$W/bc0.pid"
		P="$(cat "$W/bc0.pid")"
		topo_wait_log "$W/bc0.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:03:01 \
			--mode discover --no-bcast-flag --secs 4 --out "$W/bc0.client.jsonl" \
			>"$W/bc0.result" 2>&1 || true
		topo_run cli ip -s link show ceth0 >"$W/bc0.links" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	O0="$(grepf "$W/bc0.client.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=broadcast_default" \
		"offer=$(getf "$O0" msg)" "reply_ip_dst=$(getf "$O0" ip_dst)" \
		"reply_eth_dst=$(getf "$O0" eth_dst)" "reply_bcast_flag=$(getf "$O0" bcast_flag)"
	# 默认：无 flag 时 dnsmasq 会 ARP 注入后单播到 yiaddr（dhcp.c 476-488）
	case_check "r$CASE_RUN.default_unicast_to_yiaddr" "1" \
		"$([ "$(getf "$O0" ip_dst)" = "$(getf "$O0" yiaddr)" ] && echo 1 || echo 0)"

	: >"$W/bc1.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/bc1.leases"; echo "no-ping"; echo "dhcp-broadcast"; } >"$W/bc1.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/bc1.conf" "$W/bc1.srv.log" >"$W/bc1.pid"
		P="$(cat "$W/bc1.pid")"
		topo_wait_log "$W/bc1.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:03:01 \
			--mode discover --no-bcast-flag --secs 4 --out "$W/bc1.client.jsonl" \
			>"$W/bc1.result" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	O1="$(grepf "$W/bc1.client.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=broadcast_forced" \
		"offer=$(getf "$O1" msg)" "reply_ip_dst=$(getf "$O1" ip_dst)" \
		"reply_bcast_flag=$(getf "$O1" bcast_flag)"
	case_check "r$CASE_RUN.forced_broadcast_255" "255.255.255.255" "$(getf "$O1" ip_dst)"
	case_check "r$CASE_RUN.forced_broadcast_flag_set" "True" "$(getf "$O1" bcast_flag)"

	# ---------------------------------------------------------------- A4 reply-delay
	: >"$W/d0.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/d0.leases"; echo "no-ping"; } >"$W/d0.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/d0.conf" "$W/d0.srv.log" >"$W/d0.pid"
		P="$(cat "$W/d0.pid")"
		topo_wait_log "$W/d0.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:04:01 \
			--mode discover --xid 0x11110001 --secs 4 --out "$W/d0.client.jsonl" \
			>"$W/d0.result" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	: >"$W/d2.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/d2.leases"; echo "no-ping"; echo "dhcp-reply-delay=2"; } >"$W/d2.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/d2.conf" "$W/d2.srv.log" >"$W/d2.pid"
		P="$(cat "$W/d2.pid")"
		topo_wait_log "$W/d2.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:04:01 \
			--mode discover --xid 0x11110002 --secs 6 --out "$W/d2.client.jsonl" \
			>"$W/d2.result" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	# 用 tx→rx 的时间差
	deltas() {
		python3 - "$1" <<'PY'
import json,sys
tx=rx=None
for line in open(sys.argv[1]):
    d=json.loads(line)
    if d.get("ev")=="tx" and tx is None: tx=d["ts"]
    if d.get("ev")=="rx" and d.get("msg")=="OFFER" and rx is None: rx=d["ts"]
print("%.3f" % (rx-tx) if tx and rx else "NA")
PY
	}
	D0="$(deltas "$W/d0.client.jsonl")"; D2="$(deltas "$W/d2.client.jsonl")"
	DELAY_OK="$(python3 -c "import sys;a='$D0';b='$D2';
try: print(1 if float(b)-float(a)>=1.5 else 0)
except Exception: print(0)")"
	case_obs "run=$CASE_RUN" "phase=reply_delay" "tx_to_offer_no_delay=${D0}s" \
		"tx_to_offer_delay2=${D2}s" "delta_ge_1.5s=$DELAY_OK"
	case_check "r$CASE_RUN.reply_delay_shifts_offer" "1" "$DELAY_OK"

	# ---------------------------------------------------------------- A5 no-override
	: >"$W/ov0.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/ov0.leases"; echo "no-ping"
	  echo "dhcp-boot=pxelinux.0,boothost,10.66.0.1"; } >"$W/ov0.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/ov0.conf" "$W/ov0.srv.log" >"$W/ov0.pid"
		P="$(cat "$W/ov0.pid")"
		topo_wait_log "$W/ov0.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:05:01 \
			--mode discover --prl 1,3,6,66,67 --secs 4 --out "$W/ov0.client.jsonl" \
			>"$W/ov0.result" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	: >"$W/ov1.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/ov1.leases"; echo "no-ping"
	  echo "dhcp-boot=pxelinux.0,boothost,10.66.0.1"; echo "dhcp-no-override"; } >"$W/ov1.conf"
	{
		topo_dnsmasq srv "$CASE_BIN" "$W/ov1.conf" "$W/ov1.srv.log" >"$W/ov1.pid"
		P="$(cat "$W/ov1.pid")"
		topo_wait_log "$W/ov1.srv.log" 'sockets bound' 20 || true
		topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:05:01 \
			--mode discover --prl 1,3,6,66,67 --secs 4 --out "$W/ov1.client.jsonl" \
			>"$W/ov1.result" 2>&1 || true
		topo_stop_pid "$P"
	} >/dev/null 2>&1
	V0="$(grepf "$W/ov0.client.jsonl" '"msg": "OFFER"')"
	V1="$(grepf "$W/ov1.client.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=no_override" \
		"default:opt66=$(getf "$V0" opt66)" "default:opt67=$(getf "$V0" opt67)" \
		"default:file=$(getf "$V0" bootp_file)" "default:sname=$(getf "$V0" bootp_sname)" \
		"default:siaddr=$(getf "$V0" siaddr)"
	case_obs "run=$CASE_RUN" "phase=no_override" \
		"nooverride:opt66=$(getf "$V1" opt66)" "nooverride:opt67=$(getf "$V1" opt67)" \
		"nooverride:file=$(getf "$V1" bootp_file)" "nooverride:sname=$(getf "$V1" bootp_sname)" \
		"nooverride:siaddr=$(getf "$V1" siaddr)"
	case_check "r$CASE_RUN.override_moves_to_opts" "pxelinux.0" "$(getf "$V0" opt67)"
	case_check "r$CASE_RUN.override_clears_file_field" "" "$(getf "$V0" bootp_file)"
	case_check "r$CASE_RUN.no_override_keeps_file_field" "pxelinux.0" "$(getf "$V1" bootp_file)"
	case_check "r$CASE_RUN.no_override_no_opt67" "-" "$(getf "$V1" opt67)"
	case_check "r$CASE_RUN.no_override_keeps_sname" "boothost" "$(getf "$V1" bootp_sname)"

	# ---------------------------------------------------------------- A6 dhcp-host 匹配
	: >"$W/h_mac.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/h_mac.leases"; echo "no-ping"
	  echo "dhcp-host=02:00:00:66:06:01,10.66.0.111,host-by-mac"; } >"$W/h_mac.conf"
	run_once "$W" "$W/h_mac.conf" h_mac --mac 02:00:00:66:06:01 --mode discover --hostname whatever --secs 4
	MH="$(grepf "$W/h_mac.client.jsonl" '"msg": "OFFER"')"

	: >"$W/h_clid.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/h_clid.leases"; echo "no-ping"
	  echo "dhcp-host=id:01:02:00:00:66:06:02,10.66.0.112,host-by-clid"; } >"$W/h_clid.conf"
	# client-id = 01 + MAC(02:00:00:66:06:02) → hex 0102000066 0602
	run_once "$W" "$W/h_clid.conf" h_clid --mac 02:00:00:66:06:02 \
		--mode discover --client-id 0x01020000660602 --hostname byclid --secs 4
	CH="$(grepf "$W/h_clid.client.jsonl" '"msg": "OFFER"')"

	: >"$W/h_name.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/h_name.leases"; echo "no-ping"
	  echo "dhcp-host=host-by-name,10.66.0.113"; } >"$W/h_name.conf"
	run_once "$W" "$W/h_name.conf" h_name --mac 02:00:00:66:06:03 \
		--mode discover --hostname host-by-name --secs 4
	NH="$(grepf "$W/h_name.client.jsonl" '"msg": "OFFER"')"

	case_obs "run=$CASE_RUN" "phase=dhcp_host_match" \
		"by_mac=$(getf "$MH" yiaddr)" "by_clid=$(getf "$CH" yiaddr)" "by_name=$(getf "$NH" yiaddr)"
	case_check "r$CASE_RUN.host_by_mac" "10.66.0.111" "$(getf "$MH" yiaddr)"
	case_check "r$CASE_RUN.host_by_clid" "10.66.0.112" "$(getf "$CH" yiaddr)"
	case_check "r$CASE_RUN.host_by_hostname" "10.66.0.113" "$(getf "$NH" yiaddr)"
	# 静态登记地址不属于动态池，也应可分配
	case_check "r$CASE_RUN.host_static_outside_pool" "1" \
		"$([ "$(getf "$MH" yiaddr)" = "10.66.0.111" ] && echo 1 || echo 0)"

	# ---------------------------------------------------------------- A7 dhcp-ignore
	: >"$W/ig.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/ig.leases"; echo "no-ping"
	  echo "dhcp-mac=set:blocked,02:00:00:66:07:*"
	  echo "dhcp-ignore=tag:blocked"; } >"$W/ig.conf"
	run_once "$W" "$W/ig.conf" ig --mac 02:00:00:66:07:01 --mode discover --secs 4
	IGO="$(grepf "$W/ig.client.jsonl" '"msg": "OFFER"')"
	case_obs "run=$CASE_RUN" "phase=dhcp_ignore" "offer=$([ -n "$IGO" ] && echo 1 || echo 0)" \
		"log=$(grep -E 'ignored' "$W/ig.srv.log" | head -1 || true)"
	case_check "r$CASE_RUN.ignore_blocks_offer" "0" "$([ -n "$IGO" ] && echo 1 || echo 0)"
	case_check "r$CASE_RUN.ignore_no_lease" "0" "$(wc -l <"$W/ig.leases" | tr -d ' ')"

	# ---------------------------------------------------------------- A8 dhcp-ignore-names
	: >"$W/n0.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/n0.leases"; echo "no-ping"
	  echo "dhcp-script=$CASE_ART/run$CASE_RUN/rec.sh"
	  echo "dhcp-host=02:00:00:66:08:99,10.66.0.199,confname"; } >"$W/n0.conf"
	cat >"$W/rec.sh" <<'EOS'
#!/bin/sh
printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >>"$REC_LOG"
EOS
	chmod +x "$W/rec.sh"
	export REC_LOG="$W/n0.script.log"; : >"$REC_LOG"
	run_once "$W" "$W/n0.conf" n0 --mac 02:00:00:66:08:01 --mode dora --hostname claimedname --secs 5
	L0="$(awk 'NF{print $4; exit}' "$W/n0.leases")"

	: >"$W/n1.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/n1.leases"; echo "no-ping"
	  echo "dhcp-script=$CASE_ART/run$CASE_RUN/rec.sh"
	  echo "dhcp-ignore-names"; } >"$W/n1.conf"
	export REC_LOG="$W/n1.script.log"; : >"$REC_LOG"
	run_once "$W" "$W/n1.conf" n1 --mac 02:00:00:66:08:02 --mode dora --hostname claimedname --secs 5
	L1="$(awk 'NF{print $4; exit}' "$W/n1.leases")"
	case_obs "run=$CASE_RUN" "phase=ignore_names" \
		"default_lease_hostname=$L0" "ignore_names_lease_hostname=$L1" \
		"default_script=$(cat "$W/n0.script.log" | head -1)" \
		"ignore_script=$(cat "$W/n1.script.log" | head -1)"
	case_check "r$CASE_RUN.name_accepted_by_default" "claimedname" "$L0"
	case_check "r$CASE_RUN.name_ignored_with_option" "*" "$L1"
	case_check_match "r$CASE_RUN.script_hostname_empty_when_ignored" '^add\|[^|]*\|[^|]*\|$' \
		"$(cat "$W/n1.script.log" | head -1)"

	# ---------------------------------------------------------------- A9 dhcp-ignore-clid
	: >"$W/cl.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/cl.leases"; echo "no-ping"; } >"$W/cl0.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/cl0.conf" "$W/cl0.srv.log" >"$W/cl0.pid"
	P="$(cat "$W/cl0.pid")"; topo_wait_log "$W/cl0.srv.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:09:01 \
		--mode dora --client-id 0xaabbccdd --hostname clidA --secs 5 \
		--out "$W/cl0a.jsonl" >"$W/cl0a.result" 2>&1 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:09:01 \
		--mode dora --client-id 0x11223344 --hostname clidB --secs 5 \
		--out "$W/cl0b.jsonl" >"$W/cl0b.result" 2>&1 || true
	topo_stop_pid "$P"
	NC0="$(wc -l <"$W/cl.leases" | tr -d ' ')"

	: >"$W/cl1.leases"
	{ common_head; echo "dhcp-range=10.66.0.50,10.66.0.99,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/cl1.leases"; echo "no-ping"; echo "dhcp-ignore-clid"; } >"$W/cl1.conf"
	topo_dnsmasq srv "$CASE_BIN" "$W/cl1.conf" "$W/cl1.srv.log" >"$W/cl1.pid"
	P="$(cat "$W/cl1.pid")"; topo_wait_log "$W/cl1.srv.log" 'sockets bound' 20 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:09:02 \
		--mode dora --client-id 0xaabbccdd --hostname clidC --secs 5 \
		--out "$W/cl1a.jsonl" >"$W/cl1a.result" 2>&1 || true
	topo_run cli python3 "$PROBE" client --iface ceth0 --mac 02:00:00:66:09:02 \
		--mode dora --client-id 0x11223344 --hostname clidD --secs 5 \
		--out "$W/cl1b.jsonl" >"$W/cl1b.result" 2>&1 || true
	topo_stop_pid "$P"
	NC1="$(wc -l <"$W/cl1.leases" | tr -d ' ')"
	case_obs "run=$CASE_RUN" "phase=ignore_clid" "default_lease_count=$NC0" \
		"ignore_clid_lease_count=$NC1" \
		"default_addrs=$(awk 'NF{print $3}' "$W/cl.leases" | tr '\n' ',' )" \
		"ignore_clid_addrs=$(awk 'NF{print $3}' "$W/cl1.leases" | tr '\n' ',')"
	# 默认：同 MAC 不同 client-id 是两个客户端 → 两条租约
	case_check "r$CASE_RUN.clid_split_default" "2" "$NC0"
	# --dhcp-ignore-clid：同 MAC 视为同一主机 → 一条租约
	case_check "r$CASE_RUN.ignore_clid_single_lease" "1" "$NC1"

	# ---------------------------------------------------------------- A10 shared-network
	# 设计：第一个池只有 1 个地址（10.66.0.50，与 seth0 同网段）；
	# 第二个池 10.66.1.0/24 不在任何接口上。第一个客户端占用唯一地址后，
	# 第二个客户端只有两种结局：无地址（未配 shared-network）或 10.66.1.x（配了）。
	snrun() {
		local conf="$1" tag="$2" ncli="$3"
		topo_dnsmasq srv "$CASE_BIN" "$conf" "$W/$tag.srv.log" >"$W/$tag.pid"
		local pid; pid="$(cat "$W/$tag.pid")"
		topo_wait_log "$W/$tag.srv.log" 'sockets bound' 20 || true
		# 第一个客户端走完整 DORA（真正占用地址），其余只 DISCOVER。
		topo_run cli python3 "$PROBE" client --iface ceth0 \
			--mac "02:00:00:66:0a:01" --mode dora --secs 5 \
			--out "$W/$tag.1.jsonl" >"$W/$tag.1.result" 2>&1 || true
		local i=2
		while [ "$i" -le "$ncli" ]; do
			topo_run cli python3 "$PROBE" client --iface ceth0 \
				--mac "02:00:00:66:0a:0$i" --mode discover --secs 4 \
				--out "$W/$tag.$i.jsonl" >"$W/$tag.$i.result" 2>&1 || true
			i=$((i + 1))
		done
		topo_stop_pid "$pid"
	}
	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.50,255.255.255.0,1h"
	  echo "dhcp-range=10.66.1.50,10.66.1.60,255.255.255.0,1h"
	  echo "dhcp-leasefile=$W/sn0.leases"; echo "no-ping"; } >"$W/sn0.conf"
	: >"$W/sn0.leases"
	snrun "$W/sn0.conf" sn0 2
	SN0A="$(grepf "$W/sn0.1.jsonl" '"msg": "OFFER"')"
	SN0B="$(grepf "$W/sn0.2.jsonl" '"msg": "OFFER"')"
	SN0_LOG="$(grep -E 'no address available|DHCPOFFER' "$W/sn0.srv.log" | head -4 || true)"

	{ common_head
	  echo "dhcp-range=10.66.0.50,10.66.0.50,255.255.255.0,1h"
	  echo "dhcp-range=10.66.1.50,10.66.1.60,255.255.255.0,1h"
	  echo "shared-network=seth0,10.66.1.0"
	  echo "dhcp-leasefile=$W/sn1.leases"; echo "no-ping"; } >"$W/sn1.conf"
	: >"$W/sn1.leases"
	snrun "$W/sn1.conf" sn1 2
	SN1A="$(grepf "$W/sn1.1.jsonl" '"msg": "OFFER"')"
	SN1B="$(grepf "$W/sn1.2.jsonl" '"msg": "OFFER"')"
	SN1_LOG="$(grep -E 'no address available|DHCPOFFER' "$W/sn1.srv.log" | head -4 || true)"

	case_obs "run=$CASE_RUN" "phase=shared_network" \
		"without:first=$(getf "$SN0A" yiaddr)" "without:second=$(getf "$SN0B" yiaddr)" \
		"without:log=$(printf '%s' "$SN0_LOG" | tr '\n' '|')"
	case_obs "run=$CASE_RUN" "phase=shared_network" \
		"with:first=$(getf "$SN1A" yiaddr)" "with:second=$(getf "$SN1B" yiaddr)" \
		"with:log=$(printf '%s' "$SN1_LOG" | tr '\n' '|')"
	case_check "r$CASE_RUN.shared_first_pool_serves" "10.66.0.50" "$(getf "$(grepf "$W/sn0.1.jsonl" '"msg": "ACK"')" yiaddr)"
	# 未配 shared-network：第一池耗尽后第二个池不属于到达接口的网段 → 无 OFFER
	case_check "r$CASE_RUN.shared_second_pool_unreachable_without" "-" "$(getf "$SN0B" yiaddr)"

	# 配了 shared-network：第二个池可用
	case_check "r$CASE_RUN.shared_second_pool_reachable" "10.66.1" "$(getf "$SN1B" yiaddr | cut -d. -f1-3)"
	case_check_match "r$CASE_RUN.shared_no_address_log" 'no address available' "$(cat "$W/sn0.srv.log")"

	topo_cleanup
	_TOPO_NETNS=(); _TOPO_PID=()
	sleep 0.2
done

case_end
