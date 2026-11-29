#!/usr/bin/env bash
# cases/relay-lib-topo.sh
#
# relay 用例共用的多 netns 拓扑与 dnsmasq 生命周期函数。只被 source，不单独执行。
#
# 为什么需要多 netns：
#   单 netns 内的 veth 对会回环（README §4），无法区分"广播被同机另一端听到"
#   与"真的经 relay 转发"。所以 client / relay / server 各占一个 netns，
#   veth 两端分属不同 netns，报文必须真的跨 netns 走。
#
# 约束（实测）：
#   * 只有 unshare -Urn --map-root-user 内有 CAP_NET_ADMIN/CAP_NET_RAW。
#   * userns 内 /proc/self/setgroups == deny，dnsmasq 必须 -d 前台运行。
#   * 每个 netns 由一个 `unshare -n -- sleep infinity` 进程持有；用 nsenter 进入。
#   * dnsmasq 的 --log-facility=- 写 stderr，由 shell 重定向 (README §4.3)。
#
# 用法：
#   . "$SELF_DIR/relay-lib-topo.sh"
#   topo_spawn_netns <name>          # 建立并记录持有进程 pid 到 _TOPO_PID[<name>]
#   topo_veth <a> <ifA> <b> <ifB>    # 跨两个 netns 建 veth 对
#   topo_ip <name> <ip/prefix> <if>  # 在 netns 内配地址
#   topo_up <name> <if>
#   topo_dnsmasq <name> <bin> <conf> <log>   # 前台 dnsmasq + stderr 重定向，打印 pid
#   topo_client <name> <probe.py> <args...>

# shellcheck shell=bash

_TOPO_NETNS=()
declare -A _TOPO_PID=()
_TOPO_PROCS=()

topo_cleanup() {
	local p
	for p in "${_TOPO_PROCS[@]:-}"; do
		[ -n "$p" ] && kill -TERM "$p" 2>/dev/null || true
	done
	for p in "${_TOPO_PROCS[@]:-}"; do
		[ -n "$p" ] && wait "$p" 2>/dev/null || true
	done
	_TOPO_PROCS=()
}
topo_install_trap() {
	# shellcheck disable=SC2064
	trap 'topo_cleanup' EXIT INT TERM
}

topo_spawn_netns() {
	local name="$1"
	unshare -n -- sleep 100000 >/dev/null 2>&1 &
	local pid=$!
	_TOPO_PROCS+=("$pid")
	_TOPO_PID["$name"]="$pid"
	_TOPO_NETNS+=("$name")
	local i=0
	while [ ! -e "/proc/$pid/ns/net" ] && [ "$i" -lt 100 ]; do
		sleep 0.05
		i=$((i + 1))
	done
	[ -e "/proc/$pid/ns/net" ] || { echo "FAIL netns $name 未就绪" >&2; return 1; }
}

topo_pid() { printf '%s' "${_TOPO_PID[$1]}"; }

# 在指定 netns 里执行命令
topo_run() {
	local name="$1"
	shift
	nsenter -t "$(topo_pid "$name")" -n -- "$@"
}

topo_veth() {
	local na="$1" ifa="$2" nb="$3" ifb="$4"
	ip link add "$ifa" type veth peer name "$ifb" || return 1
	ip link set "$ifa" netns "$(topo_pid "$na")" || return 1
	ip link set "$ifb" netns "$(topo_pid "$nb")" || return 1
}

topo_ip() { topo_run "$1" ip addr add "$2" dev "$3"; }
topo_up() { topo_run "$1" ip link set "$2" up; }
topo_route() { topo_run "$1" ip route add "$2" via "$3"; }
topo_mac() { topo_run "$1" ip link set dev "$2" address "$3"; }
topo_lo() { topo_run "$1" ip link set lo up 2>/dev/null || true; }

# 起 dnsmasq（前台 -d）并把 stderr 落到 <log>。stdout 打印 pid。
# 额外参数追加在 --conf-file 之后。
topo_dnsmasq() {
	local name="$1" bin="$2" conf="$3" log="$4"
	shift 4
	: >"$log"
	topo_run "$name" "$bin" -d --log-facility=- --conf-file="$conf" "$@" \
		>>"$log" 2>&1 &
	local pid=$!
	_TOPO_PROCS+=("$pid")
	printf '%s' "$pid"
}

# 等待日志出现某个模式
topo_wait_log() {
	local log="$1" pat="$2" tmo="${3:-20}"
	local i=0
	while [ "$i" -lt $((tmo * 10)) ]; do
		[ -f "$log" ] && grep -Eq -- "$pat" "$log" 2>/dev/null && return 0
		sleep 0.1
		i=$((i + 1))
	done
	return 1
}

# 在 netns 内跑探针（AF_PACKET 需要该 netns 的 CAP_NET_RAW）
topo_probe() {
	local name="$1"
	shift
	topo_run "$name" env "$@"
}

topo_stop_pid() {
	local pid="$1"
	[ -n "$pid" ] || return 0
	kill -TERM "$pid" 2>/dev/null || true
	local i=0
	while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 50 ]; do
		sleep 0.1
		i=$((i + 1))
	done
	kill -KILL "$pid" 2>/dev/null || true
	wait "$pid" 2>/dev/null || true
}

# 两 netns 的 server+client 拓扑（lease-/script-/alloc- 用例共用）。
# 参数：<server 地址/前缀> <client MAC>
# 建好后：server 侧接口 seth0，client 侧接口 ceth0。
topo_pair() {
	local srv_cidr="$1" cli_mac="$2"
	topo_spawn_netns cli
	topo_spawn_netns srv
	topo_veth cli ceth0 srv seth0
	topo_lo cli
	topo_lo srv
	topo_ip srv "$srv_cidr" seth0
	topo_mac cli ceth0 "$cli_mac"
	topo_up srv seth0
	topo_up cli ceth0
}
