#!/usr/bin/env bash
# harness/dnsmasq/cases/lib/case-net.sh
#
# cases/ 下 matrix*/probe*/pxemode*/dhcpv6 这批用例的公共装配层。只被 source，不单独执行。
#
# 作用（这些用例原来各自重复的样板）：
#   1. 解析被测二进制 DM：默认取 build-dnsmasq.sh 的产物 ${DMSQ_BUILD_DIR:-/tmp/dmsq-build}/dnsmasq；
#      产物不存在时按 CASE_PROFILE 现场构建。**不再指向任何本地克隆。**
#   2. 统一结果目录：OUT=${OUT:-/tmp/loimi-dnsmasq-cases/<UTC 时间戳>-<label>}，
#      工作子目录 W=$OUT/work；脚本不写源码树（dmsq_refuse_source_write 守卫）。
#   3. 统一隔离：未在 userns 内则 exec unshare -Urn --map-root-user 重新执行自身，
#      因此调用方不再需要手写 unshare 前缀。
#   4. 统一清理：所有后台进程（netns 持有进程、dnsmasq 实例）经 dmsq_track_pid 登记，
#      EXIT/INT/TERM 时由 dmsq_cleanup 收尾；veth 随 netns 销毁消失。
#   5. 打印本次所用二进制的 sha256/字节/profile，便于把结果锚定到构建身份。
#
# 约束（与 README.md §0/§4 一致）：dnsmasq 一律 -d 前台运行；日志用 --log-facility=-
# 由 shell 重定向；不用 --log-facility=<file>（userns 内无法 chown）。
#
# 归属：本文件由 task-4（实验资产迁移）新增，只服务 matrix*/probe*/dhcpv6 用例。
# 其他任务的 tftp-*/relay-*/lease-*/script-*/v6-*/ra-*/dns-* 用例各自独立，不受影响。
# shellcheck shell=bash

CASE_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
CASES_DIR="$(cd "$CASE_LIB_DIR/.." && pwd -P)"
HARNESS_DIR="$(cd "$CASES_DIR/.." && pwd -P)"

# 复用 harness 的通用函数：日志、源码树写保护、PID 登记与清理。
# shellcheck source=../../lib/common.sh
. "$HARNESS_DIR/lib/common.sh"

# 树外构建产物目录（可丢弃）。DM 显式给出时优先用 DM。
# CASE_DEFAULT_* 是给本族用例在 **source 本文件之前** 声明默认值的入口：
#   CASE_DEFAULT_PROFILE=minimal CASE_DEFAULT_BUILD_DIR=/tmp/dmsq-build-min
# 例：dhcpv6/* 用例被测的是 minimal profile（记录中的 49008f26…）。
DMSQ_BUILD_DIR="${DMSQ_BUILD_DIR:-${CASE_DEFAULT_BUILD_DIR:-/tmp/dmsq-build}}"
CASE_PROFILE="${CASE_PROFILE:-${CASE_DEFAULT_PROFILE:-dhcpv4pxe}}"
CASE_ARTIFACT_ROOT="${CASE_ARTIFACT_ROOT:-/tmp/loimi-dnsmasq-cases}"

# 用例统一使用的线级探针（可发任意 DISCOVER/REQUEST、可改端口与 ciaddr）。
PROBE="${PROBE:-$CASES_DIR/dhcp-probe.py}"

# ------------------------------------------------------------------ 二进制解析

# 从 build-dnsmasq.sh 的 profile 表取期望哈希（取不到就返回空，不视为错误）。
case_profile_sha() {
	"$HARNESS_DIR/build-dnsmasq.sh" --list-profiles 2>/dev/null |
		awk -v p="$1" '$1 == p { print $3 }'
}

# 用法：case_resolve_dm
# 解析并校验被测二进制，打印 CASE_BINARY / CASE_VERSION / CASE_DM 行到 stdout。
case_resolve_dm() {
	if [ -n "${DM:-}" ]; then
		[ -x "$DM" ] || dmsq_die "DM 不可执行：$DM"
	else
		DM="$DMSQ_BUILD_DIR/dnsmasq"
		if [ ! -x "$DM" ]; then
			dmsq_info "未找到 $DM，按 profile=$CASE_PROFILE 现场构建（树外构建，不写源码树）"
			"$HARNESS_DIR/build-dnsmasq.sh" --profile "$CASE_PROFILE" \
				--out "$DMSQ_BUILD_DIR" >&2 ||
				dmsq_die "build-dnsmasq.sh 失败（profile=$CASE_PROFILE）"
		fi
		[ -x "$DM" ] || dmsq_die "构建结束但产物不可执行：$DM"
	fi
	DM="$(cd "$(dirname "$DM")" && pwd -P)/$(basename "$DM")"

	local sha size expect version
	sha="$(sha256sum "$DM" | cut -d' ' -f1)"
	size="$(stat -c%s "$DM")"
	version="$("$DM" --version 2>/dev/null | head -1)"

	expect="$(case_profile_sha "$CASE_PROFILE" || true)"
	if [ -n "$expect" ] && [ "$expect" != "$sha" ]; then
		dmsq_warn "二进制哈希不等于 profile $CASE_PROFILE 的记录值（期望 ${expect}，实际 ${sha}）"
		dmsq_warn "多半是显式 DM 指向了别的构建，或工具链/宿主库不同；结论须与该哈希一起引用"
	fi

	printf 'CASE_BINARY profile=%s sha256=%s bytes=%s\n' "$CASE_PROFILE" "$sha" "$size"
	printf 'CASE_VERSION %s\n' "$version"
	printf 'CASE_DM %s\n' "$DM"
}

# ------------------------------------------------------------------ 结果目录

# 用法：case_init_out <label>
# 设置 OUT / W 并建立目录。OUT 可外部覆盖；拒绝落在只读源码树内。
case_init_out() {
	local label="${1:-case}"
	if [ -z "${OUT:-}" ]; then
		OUT="$CASE_ARTIFACT_ROOT/$(date -u +%Y%m%dT%H%M%SZ)-${label}"
	fi
	dmsq_refuse_source_write "$OUT"
	mkdir -p "$OUT"
	OUT="$(cd "$OUT" && pwd -P)"
	W="$OUT/work"
	mkdir -p "$W"
	printf 'CASE_OUT %s\n' "$OUT"
}

# ------------------------------------------------------------------ 隔离

# 用法：case_reexec_in_userns "$0" "$@"
# 已在隔离内则立即返回；否则带必要环境变量 exec 到 user+net namespace。
case_reexec_in_userns() {
	local script="$1"
	shift
	[ "${DMSQ_IN_USERNS:-0}" = "1" ] && return 0
	dmsq_have unshare || dmsq_die "缺少 unshare（util-linux）"
	dmsq_info "进入隔离 user+net namespace：unshare -Urn --map-root-user"
	exec unshare -Urn --map-root-user -- env \
		DMSQ_IN_USERNS=1 \
		DMSQ_SRC="$DMSQ_SRC" \
		DMSQ_ARTIFACTS="$DMSQ_ARTIFACTS" \
		DMSQ_BUILD_DIR="$DMSQ_BUILD_DIR" \
		CASE_PROFILE="$CASE_PROFILE" \
		CASE_ARTIFACT_ROOT="$CASE_ARTIFACT_ROOT" \
		DM="${DM:-}" \
		OUT="${OUT:-}" \
		PROBE="$PROBE" \
		"$script" "$@"
}

# ------------------------------------------------------------------ 拓扑

# 用法：case_spawn_netns
# 起一个持有**新** netns 的后台进程，PID 写入全局 CASE_NETNS_PID。
#
# 不能只等 /proc/<pid>/ns/net 出现：该链接在 unshare 生效前后都存在，进程刚 fork 出来时
# 它仍指向调用者的 netns。必须比较 inode 直到不同，否则 `ip link set X netns <pid>`
# 会把接口搬回当前 ns 而看似成功（实测踩过：子 ns 里看不到 v1）。
case_spawn_netns() {
	dmsq_have unshare || dmsq_die "缺少 unshare（util-linux）"
	local own i=0
	own="$(readlink /proc/self/ns/net)"
	unshare -n -- sleep infinity &
	CASE_NETNS_PID=$!
	dmsq_track_pid "$CASE_NETNS_PID"
	while [ "$i" -lt 100 ]; do
		if [ "$(readlink "/proc/$CASE_NETNS_PID/ns/net" 2>/dev/null)" != "$own" ]; then
			return 0
		fi
		sleep 0.05
		i=$((i + 1))
	done
	dmsq_die "子 netns 未就绪（pid=$CASE_NETNS_PID）"
}

# 用法：case_veth_pair <srv_if> <cli_if> [srv_addr] [cli_mac]
# 建一对 veth、两端 up、服务端配地址、客户端可选设 MAC。
case_veth_pair() {
	local srv="$1" cli="$2" addr="${3:-}" mac="${4:-}"
	dmsq_have ip || dmsq_die "缺少 iproute2 的 ip 命令"
	dmsq_veth_pair "$srv" "$cli"
	dmsq_link_up lo
	dmsq_link_up "$srv"
	dmsq_link_up "$cli"
	[ -n "$addr" ] && dmsq_addr_add "$addr" "$srv"
	[ -n "$mac" ] && dmsq_link_mac "$cli" "$mac"
	return 0
}

# 用法：case_bridge3 <br> <if_a> <if_b> <cli_if> <addr_a> <addr_b>
# Linux bridge + 三对 veth：让两个 dnsmasq 实例各持**不同**接口地址，
# 从而得到可区分的 server identifier（matrix8.sh 往一块网卡加两个地址做不到这点，
# 见 docs/research/dnsmasq-dhcp-experiments.md §5.4 与能力版图 §3.9）。
case_bridge3() {
	local br="$1" a="$2" b="$3" cli="$4" addr_a="$5" addr_b="$6"
	dmsq_bridge_create "$br"
	case_veth_pair "$a" "${a}c"
	case_veth_pair "$b" "${b}c"
	case_veth_pair "x$cli" "$cli"
	ip link set "${a}c" master "$br"
	ip link set "${b}c" master "$br"
	ip link set "x$cli" master "$br"
	dmsq_addr_add "$addr_a" "$a"
	dmsq_addr_add "$addr_b" "$b"
}

# ------------------------------------------------------------------ dnsmasq 生命周期

# 用法：case_start_srv <conf> <log>
# 用 -d 前台启动一个实例，日志重定向到 <log>；PID 写入全局 CASE_SRV_PID。
# **必须**这样取 PID：`pid="$(case_start_srv …)"` 会让函数在子 shell 里跑，
# 后台进程虽存活，但 dmsq_track_pid 只记在子 shell 的数组里，EXIT trap 就收不到它，
# 于是留下孤儿 dnsmasq（实测踩过：残留进程继续占着 67/4011）。
case_start_srv() {
	local conf="$1" log="$2"
	: >"$log"
	"$DM" -d -C "$conf" --log-facility=- >>"$log" 2>&1 &
	CASE_SRV_PID=$!
	dmsq_track_pid "$CASE_SRV_PID"
	return 0
}

# 用法：case_stop_srv <pid>
case_stop_srv() {
	[ -n "${1:-}" ] || return 0
	kill "$1" 2>/dev/null || true
	wait "$1" 2>/dev/null || true
}

# 用法：case_wait_ready <pid> <log> [秒] [grep -E 正则]
# 等到日志出现就绪标记；进程提前退出则打印日志并 die。
# 默认等 DHCP socket 绑定行。没有 dhcp-range 的配置（例如只配 dhcp-option-pxe）不会
# 打印该行，此时用第 4 个参数改成就绪标记（曾因此误判为启动失败）。
case_wait_ready() {
	local pid="$1" log="$2" secs="${3:-20}"
	local pattern="${4:-DHCP, sockets bound|DHCPv6, sockets bound}"
	local i=0
	while [ "$i" -lt "$((secs * 10))" ]; do
		kill -0 "$pid" 2>/dev/null || {
			cat "$log" >&2 || true
			dmsq_die "dnsmasq 启动失败（pid=$pid），日志：$log"
		}
		grep -Eq "$pattern" "$log" 2>/dev/null && return 0
		sleep 0.1
		i=$((i + 1))
	done
	dmsq_die "dnsmasq ${secs}s 内未就绪，日志：$log"
}
