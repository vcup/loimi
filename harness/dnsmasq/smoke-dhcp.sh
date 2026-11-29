#!/usr/bin/env bash
# harness/dnsmasq/smoke-dhcp.sh
#
# 最小 DHCPv4 冒烟测试：在一次性 user+net namespace 内建 veth 对，
# 起 dnsmasq（前台 -d），用 lib/dhcp_probe.py 走完 DISCOVER→OFFER→REQUEST→ACK。
#
# 用法：
#   ./smoke-dhcp.sh [--bin <dnsmasq>] [--artifacts <dir>] [--expect offer|dora]
#
# 默认 --bin /tmp/dmsq-build/dnsmasq，即 build-dnsmasq.sh 的默认产物位置。
# 退出码：0 通过；1 断言失败；2 环境不足（自动退化到 --test）
#
# 证据边界：合成报文只证明"这份二进制在这个内核 + 这份配置下会这样应答"，
# 不是真实固件行为，也不是 RFC 合规结论。详见 README.md。
set -eu

LC_ALL=C
TZ=UTC
export LC_ALL TZ

SELF_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/common.sh
. "$SELF_DIR/lib/common.sh"

BIN="${DMSQ_SMOKE_BIN:-${BIN:-/tmp/dmsq-build/dnsmasq}}"
EXPECT="${DMSQ_SMOKE_EXPECT:-dora}"
ARTIFACTS_DIR="${DMSQ_SMOKE_ARTIFACTS:-}"

# 演示用常量
SRV_IF="srv0"
CLI_IF="cli0"
CLI_MAC="02:00:00:53:00:01"
CLI_MAC_BARE="020000530001"
SRV_ADDR="10.53.0.1/24"
RANGE_START="10.53.0.50"
RANGE_END="10.53.0.99"

usage() {
	cat >&2 <<'EOF'
用法：smoke-dhcp.sh [选项]

  --bin <path>        被测 dnsmasq 二进制（默认 /tmp/dmsq-build/dnsmasq）
  --artifacts <dir>   日志落地目录（默认 /tmp/loimi-dnsmasq-artifacts 下自动命名）
  --expect offer|dora 期望的最低成功级别（默认 dora）
  -h, --help          本帮助
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
		--bin)       BIN="${2:?--bin 需要参数}"; shift 2 ;;
		--bin=*)     BIN="${1#*=}"; shift ;;
		--artifacts) ARTIFACTS_DIR="${2:?--artifacts 需要参数}"; shift 2 ;;
		--artifacts=*) ARTIFACTS_DIR="${1#*=}"; shift ;;
		--expect)    EXPECT="${2:?--expect 需要参数}"; shift 2 ;;
		--expect=*)  EXPECT="${1#*=}"; shift ;;
		-h|--help)   usage; exit 0 ;;
		*)           usage; dmsq_die "未知参数：$1" ;;
	esac
done

case "$EXPECT" in
	offer|dora) ;;
	*) dmsq_die "--expect 只能是 offer 或 dora，收到：$EXPECT" ;;
esac

# ------------------------------------------------------------------ 前置

[ -x "$BIN" ] || dmsq_die "dnsmasq 不存在或不可执行：$BIN（先跑 build-dnsmasq.sh）"
dmsq_have python3 || dmsq_die "缺少 python3（探针用标准库，不装第三方包）"

if [ -z "$ARTIFACTS_DIR" ]; then
	ARTIFACTS_DIR="$(dmsq_artifact_dir smoke)"
else
	dmsq_refuse_source_write "$ARTIFACTS_DIR"
	mkdir -p "$ARTIFACTS_DIR"
	ARTIFACTS_DIR="$(cd "$ARTIFACTS_DIR" && pwd -P)"
fi

LOG="$ARTIFACTS_DIR/dnsmasq.log"
LEASE="$ARTIFACTS_DIR/dnsmasq.leases"
PROBE_OUT="$ARTIFACTS_DIR/probe.log"
: >"$LOG"

dmsq_install_cleanup_trap

# ------------------------------------------------------------------ 配置目录

# 配置文件也放产物目录：dnsmasq 在 userns 内无法写 /etc 与 /var。
write_conf() {
	cat >"$ARTIFACTS_DIR/dnsmasq.conf" <<EOF
# smoke-dhcp.sh 生成，勿手改
port=0
no-resolv
no-hosts
interface=$SRV_IF
bind-interfaces
dhcp-range=$RANGE_START,$RANGE_END,255.255.255.0,12h
dhcp-option=option:router,10.53.0.1
dhcp-option=option:dns-server,10.53.0.1
log-dhcp
dhcp-leasefile=$LEASE
EOF
}
write_conf

# ------------------------------------------------------------------ 退化路径

# 无 userns 时无法建 veth；退化为 --test，并明确标为弱证据。
if ! dmsq_userns_available; then
	dmsq_warn "当前环境无法使用 unshare -Urn --map-root-user，退化到 --test"
	{
		dmsq_env_report
		"$BIN" --test --conf-file="$ARTIFACTS_DIR/dnsmasq.conf"
	} >"$PROBE_OUT" 2>&1 || {
		cat "$PROBE_OUT" >&2
		dmsq_die "--test 失败"
	}
	cp "$PROBE_OUT" "$LOG"
	echo "SMOKE_RESULT TEST_ONLY（弱证据：仅配置语法，无报文）"
	exit 2
fi

# ------------------------------------------------------------------ 在 userns 内执行

# 主流程写成函数，由 dmsq_reexec_in_userns 重新 exec 本脚本后在隔离内调用。
run_smoke() {
	dmsq_info "构建 veth 拓扑：$SRV_IF <-> $CLI_IF，服务端 $SRV_ADDR"
	dmsq_veth_pair "$SRV_IF" "$CLI_IF"
	dmsq_link_mac "$CLI_IF" "$CLI_MAC"
	dmsq_addr_add "$SRV_ADDR" "$SRV_IF"
	dmsq_link_up "$SRV_IF"
	dmsq_link_up "$CLI_IF"
	dmsq_link_up lo

	# dnsmasq 的 --test 先过一遍：语法错了不必等超时。
	dmsq_info "dnsmasq --test"
	"$BIN" --test --conf-file="$ARTIFACTS_DIR/dnsmasq.conf" >>"$LOG" 2>&1 ||
		dmsq_die "--test 失败，日志：$LOG"

	dmsq_info "启动 dnsmasq（前台 -d）"
	DPID="$(dmsq_dnsmasq_start "$BIN" "$LOG" "$LEASE" \
		--conf-file="$ARTIFACTS_DIR/dnsmasq.conf")"
	dmsq_ok "dnsmasq 就绪 pid=$DPID"

	# 探针需要 AF_PACKET 原始套接字
	PROBE="$SELF_DIR/lib/dhcp_probe.py"
	dmsq_info "运行 DHCP 探针"
	set +e
	IFACE="$CLI_IF" SMAC="$CLI_MAC_BARE" PROBE_TIMEOUT=8 \
		python3 "$PROBE" >>"$PROBE_OUT" 2>&1
	probe_rc=$?
	set -e

	dmsq_dnsmasq_stop "$DPID" || true

	echo "---- probe ----"
	cat "$PROBE_OUT"
	echo "---- dnsmasq (DHCP 相关) ----"
	grep -E 'DHCP(DISCOVER|OFFER|REQUEST|ACK|NAK)' "$LOG" || true
	echo "---- lease ----"
	[ -f "$LEASE" ] && cat "$LEASE" || echo "(无租约文件)"

	# 判据
	case "$probe_rc" in
		0)
			grep -q 'DHCPACK' "$LOG" || dmsq_die "探针报 DORA，但服务端日志无 DHCPACK"
			echo "SMOKE_RESULT PASS_DORA（DISCOVER→OFFER→REQUEST→ACK，租约已落盘）"
			return 0
			;;
		3)
			if [ "$EXPECT" = "offer" ]; then
				grep -q 'DHCPOFFER' "$LOG" || dmsq_die "探针报 OFFER，但服务端日志无 DHCPOFFER"
				echo "SMOKE_RESULT PASS_OFFER（最低要求满足）"
				return 0
			fi
			dmsq_die "只到 DHCPOFFER，未达 --expect dora"
			;;
		5)
			dmsq_die "探针环境错误（AF_PACKET 不可用）"
			;;
		*)
			dmsq_die "探针未收到应答（rc=$probe_rc）"
			;;
	esac
}

if [ "${DMSQ_IN_USERNS:-0}" = "1" ]; then
	run_smoke
	echo "SMOKE_ARTIFACTS=$ARTIFACTS_DIR"
	exit 0
fi

# 未在隔离内：重新 exec 进 userns。产物路径与参数通过环境变量传下去，
# 避免隔离内二次自动命名、把日志拆到两个目录。
dmsq_info "重新进入隔离 namespace 执行冒烟测试"
exec unshare -Urn --map-root-user -- env \
	DMSQ_IN_USERNS=1 \
	DMSQ_ARTIFACTS="$DMSQ_ARTIFACTS" \
	DMSQ_SRC="$DMSQ_SRC" \
	DMSQ_SMOKE_ARTIFACTS="$ARTIFACTS_DIR" \
	DMSQ_SMOKE_BIN="$BIN" \
	DMSQ_SMOKE_EXPECT="$EXPECT" \
	"$SELF_DIR/smoke-dhcp.sh"