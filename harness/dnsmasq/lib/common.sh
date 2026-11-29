#!/usr/bin/env bash
# harness/dnsmasq/lib/common.sh
#
# 隔离环境通用函数：在一次性 user+net namespace 内建 veth 拓扑、启停 dnsmasq、
# 落盘日志。本文件只被 source，不单独执行。
#
# 已实测的硬约束（细节见 ../README.md）：
#   1. 默认 netns 无 CAP_NET_ADMIN/CAP_NET_RAW，`ip link add` 直接 EPERM，
#      外层 AF_PACKET 也是 EPERM。
#   2. `unshare -Urn --map-root-user` 内可建 veth，且 AF_PACKET 可用。
#   3. userns 内 /proc/self/setgroups == deny，dnsmasq 正常降权路径失败并退出，
#      所以必须以前台 -d/--no-daemon 运行。这是 harness 约束，不是 dnsmasq 缺陷。
#   4. 拓扑与进程都随 netns 销毁而消失，因此无需复杂回滚。

# shellcheck shell=bash

# 只读源码树（证据来源）。可用环境变量覆盖，但脚本会拒绝写入其下。
DMSQ_SRC="${DMSQ_SRC:-/home/vcup/projects/dnsmasq}"

# 可丢弃产物根目录。仓库内只放脚本与记录，不放二进制。
DMSQ_ARTIFACTS="${DMSQ_ARTIFACTS:-/tmp/loimi-dnsmasq-artifacts}"

_DMSQ_TRACKED_PIDS=()
_DMSQ_TRAP_INSTALLED=0

# ------------------------------------------------------------------ 输出

dmsq_ts() { date -u +%Y-%m-%dT%H:%M:%SZ; }

dmsq_info() { printf '[%s] %s\n' "$(dmsq_ts)" "$*" >&2; }
dmsq_ok()   { printf '[%s] OK   %s\n' "$(dmsq_ts)" "$*" >&2; }
dmsq_warn() { printf '[%s] WARN %s\n' "$(dmsq_ts)" "$*" >&2; }
dmsq_die()  { printf '[%s] FAIL %s\n' "$(dmsq_ts)" "$*" >&2; exit 1; }

dmsq_have() { command -v "$1" >/dev/null 2>&1; }

# ------------------------------------------------------------------ 只读源码树守卫

# 任何创建产物目录之前调用。拒绝把产物写进只读挂载的源码树。
dmsq_refuse_source_write() {
	local target="$1"
	local src_real target_real
	src_real="$(cd "$DMSQ_SRC" 2>/dev/null && pwd -P || printf '%s' "$DMSQ_SRC")"
	target_real="$(cd "$target" 2>/dev/null && pwd -P || printf '%s' "$target")"
	case "$target_real" in
		"$src_real"|"$src_real"/*)
			dmsq_die "拒绝写入只读源码树：$target（源码根 $src_real）"
			;;
	esac
}

# ------------------------------------------------------------------ userns 再执行

# 用法：dmsq_reexec_in_userns "$0" "$@"
# 已在隔离内则立即返回；否则以 unshare -Urn --map-root-user 重新 exec 自身。
dmsq_reexec_in_userns() {
	local script="$1"
	shift
	[ "${DMSQ_IN_USERNS:-0}" = "1" ] && return 0
	dmsq_have unshare || dmsq_die "缺少 unshare（util-linux）"
	dmsq_info "进入隔离 user+net namespace：unshare -Urn --map-root-user"
	exec unshare -Urn --map-root-user -- env DMSQ_IN_USERNS=1 "$script" "$@"
}

# 当前是否具备可用 userns（用于决定退化到 --test）。
dmsq_userns_available() {
	unshare -Urn --map-root-user -- true >/dev/null 2>&1
}

# ------------------------------------------------------------------ 环境自述

# 把重建结论所需的环境信息写到指定文件（默认 stdout 指向 stderr）。
dmsq_env_report() {
	local out="${1:-/dev/stderr}"
	{
		echo "# dnsmasq harness env @ $(dmsq_ts)"
		echo "in_userns=${DMSQ_IN_USERNS:-0}"
		echo "uid=$(id -u) gid=$(id -g)"
		echo "kernel=$(uname -r)"
		echo "gcc=$(gcc --version 2>/dev/null | head -1)"
		echo "make=$(make --version 2>/dev/null | head -1)"
		echo "python3=$(python3 --version 2>&1)"
		echo "unshare=$(unshare --version 2>&1)"
		echo "git=$(git --version 2>/dev/null)"
		[ -r /proc/self/status ] &&
			grep -E '^(CapEff|CapPrm|NoNewPrivs):' /proc/self/status
		[ -r /proc/self/setgroups ] && echo "setgroups=$(cat /proc/self/setgroups)"
	} >"$out"
}

# ------------------------------------------------------------------ 产物目录

# 用法：dmsq_artifact_dir <label>
# 建一个带 UTC 时间戳的可丢弃目录并打印其路径。
dmsq_artifact_dir() {
	local label="${1:-run}"
	local dir="$DMSQ_ARTIFACTS/$(date -u +%Y%m%dT%H%M%SZ)-${label}"
	dmsq_refuse_source_write "$dir"
	mkdir -p "$dir"
	printf '%s\n' "$dir"
}

# ------------------------------------------------------------------ cleanup

dmsq_track_pid() { _DMSQ_TRACKED_PIDS+=("$1"); }

dmsq_cleanup() {
	local pid
	for pid in "${_DMSQ_TRACKED_PIDS[@]:-}"; do
		[ -n "$pid" ] && kill -TERM "$pid" 2>/dev/null || true
	done
	for pid in "${_DMSQ_TRACKED_PIDS[@]:-}"; do
		[ -n "$pid" ] && wait "$pid" 2>/dev/null || true
	done
	_DMSQ_TRACKED_PIDS=()
}

dmsq_install_cleanup_trap() {
	[ "$_DMSQ_TRAP_INSTALLED" = "1" ] && return 0
	_DMSQ_TRAP_INSTALLED=1
	trap 'dmsq_cleanup' EXIT INT TERM
}

# ------------------------------------------------------------------ netns / 拓扑

# 起一个持有 netns 的后台进程，把 PID 打到 stdout。
# 本 harness 只需要一个 netns：veth 两端在同一 netns 内也能正常收发
# （AF_PACKET 探针已实测通过），无需嵌套 nsenter。
dmsq_netns_spawn() {
	dmsq_have ip || dmsq_die "缺少 iproute2 的 ip 命令"
	local pid i=0
	unshare -n -- sleep infinity &
	pid=$!
	dmsq_track_pid "$pid"
	while [ ! -e "/proc/$pid/ns/net" ] && [ "$i" -lt 50 ]; do
		sleep 0.1
		i=$((i + 1))
	done
	[ -e "/proc/$pid/ns/net" ] || dmsq_die "子 netns 未就绪（pid=$pid）"
	printf '%s\n' "$pid"
}

dmsq_veth_pair() { ip link add "$1" type veth peer name "$2"; }
dmsq_link_up()   { ip link set "$1" up; }
dmsq_addr_add()  { ip addr add "$1" dev "$2"; }
dmsq_link_mac()  { ip link set dev "$1" address "$2"; }

dmsq_bridge_create() {
	ip link add name "$1" type bridge
	ip link set "$1" up
}

# ------------------------------------------------------------------ dnsmasq 生命周期

# 用法：dmsq_dnsmasq_start <binary> <logfile> <leasefile> [dnsmasq 参数...]
# 始终 -d（理由见文件头第 3 条）。日志走 --log-facility=- 到 stderr 再重定向：
# userns 内 dnsmasq 无法 chown 日志文件，会多打一条
# "warning: failed to change owner ... Invalid argument"。
dmsq_dnsmasq_start() {
	local bin="$1" logfile="$2" leasefile="$3"
	shift 3
	[ -x "$bin" ] || dmsq_die "dnsmasq 不可执行：$bin"

	"$bin" -d --log-facility=- --log-dhcp \
		--dhcp-leasefile="$leasefile" \
		"$@" >>"$logfile" 2>&1 &
	local pid=$!
	dmsq_track_pid "$pid"
	dmsq_wait_log "$logfile" 'DHCP, sockets bound' 20 ||
		dmsq_die "dnsmasq 20s 未就绪，日志见 $logfile"
	printf '%s\n' "$pid"
}

# 用法：dmsq_wait_log <logfile> <grep -E 正则> [timeout 秒]
dmsq_wait_log() {
	local logfile="$1" pattern="$2" timeout="${3:-10}"
	local deadline=$(( $(date +%s) + timeout ))
	while [ "$(date +%s)" -lt "$deadline" ]; do
		if [ -f "$logfile" ] && grep -Eq -- "$pattern" "$logfile" 2>/dev/null; then
			return 0
		fi
		sleep 0.1
	done
	return 1
}

dmsq_dnsmasq_stop() {
	[ -n "${1:-}" ] || return 0
	kill -TERM "$1" 2>/dev/null || true
	wait "$1" 2>/dev/null || true
}

# ------------------------------------------------------------------ 超时

dmsq_timeout() {
	local secs="$1"
	shift
	timeout --signal=TERM --kill-after=5 "$secs" "$@"
}
