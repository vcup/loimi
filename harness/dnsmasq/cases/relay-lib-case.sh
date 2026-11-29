#!/usr/bin/env bash
# cases/relay-lib-case.sh
#
# 用例脚本的共同脚手架：参数解析、userns 再执行、产物目录、机器可读结果行、退出码。
# 只被 source，不单独执行。
#
# 结果行约定（每个用例一行，stdout，便于 grep）：
#
#   CASE_BEGIN   case=<用例名> sha256=<二进制 sha256> commit=<源码 commit> ts=<UTC>
#   OBS          case=<名> key=value ...            # 观察到的单个事实
#   CHECK        case=<名> name=<断言名> expect=<值> actual=<值> verdict=PASS|FAIL|SKIP
#   CASE_RESULT  case=<名> verdict=PASS|FAIL|SKIP passed=<n> failed=<n> skipped=<n> \
#                sha256=<..> runs=<n> artifacts=<dir>
#
# 退出码：0 全部断言通过（允许 SKIP）；1 有断言 FAIL；2 环境不足（无 userns）。

# shellcheck shell=bash

CASE_NAME="$(basename "$0" .sh)"
CASE_BIN="${CASE_BIN:-/tmp/dmsq-build/dnsmasq}"
CASE_ARTIFACTS="${CASE_ARTIFACTS:-}"
CASE_REPEAT="${CASE_REPEAT:-1}"
CASE_VERBOSE="${CASE_VERBOSE:-0}"
CASE_PASS=0
CASE_FAIL=0
CASE_SKIP=0
CASE_ART=""
CASE_SHA=""
CASE_COMMIT=""
CASE_RUN=0

case_usage() {
	sed -n '3,20p' "$0" | sed 's/^# \{0,1\}//'
	cat <<'EOF'
选项：
  --bin <path>       被测 dnsmasq（默认 /tmp/dmsq-build/dnsmasq）
  --artifacts <dir>  产物目录（默认 /tmp/dnsmasq-relay-<case>-<ts>）
  --repeat <n>       重复次数（默认 1；relay 类建议 3 以上）
  --verbose          把 dnsmasq 日志也打到 stderr
  -h, --help
EOF
}

case_parse_args() {
	while [ $# -gt 0 ]; do
		case "$1" in
			--bin) CASE_BIN="${2:?}"; shift 2 ;;
			--bin=*) CASE_BIN="${1#*=}"; shift ;;
			--artifacts) CASE_ARTIFACTS="${2:?}"; shift 2 ;;
			--artifacts=*) CASE_ARTIFACTS="${1#*=}"; shift ;;
			--repeat) CASE_REPEAT="${2:?}"; shift 2 ;;
			--repeat=*) CASE_REPEAT="${1#*=}"; shift ;;
			--verbose) CASE_VERBOSE=1; shift ;;
			-h|--help) case_usage; exit 0 ;;
			*) echo "未知参数：$1" >&2; case_usage >&2; exit 1 ;;
		esac
	done
}

case_env_ok() {
	[ -x "$CASE_BIN" ] || { echo "FAIL 二进制不存在：$CASE_BIN（先跑 build-dnsmasq.sh）" >&2; exit 1; }
	command -v nsenter >/dev/null || { echo "FAIL 缺 nsenter（util-linux）" >&2; exit 1; }
	command -v python3 >/dev/null || { echo "FAIL 缺 python3" >&2; exit 1; }
	CASE_SHA="$(sha256sum "$CASE_BIN" | cut -d' ' -f1)"
	CASE_COMMIT="${DMSQ_COMMIT:-cf08eeee12b0f76a1259736c7795bfae82e08d2c}"
}

# 重新 exec 进 userns；必须在解析完参数、准备好产物目录之后调用。
# 用环境变量把状态传进去，避免隔离内二次命名。
case_reexec() {
	[ "${DMSQ_IN_USERNS:-0}" = "1" ] && return 0
	if ! unshare -Urn --map-root-user -- true >/dev/null 2>&1; then
		case_result_env_skip
	fi
	exec unshare -Urn --map-root-user -- env \
		DMSQ_IN_USERNS=1 \
		CASE_INNER=1 \
		CASE_BIN="$CASE_BIN" \
		CASE_ARTIFACTS="$CASE_ART" \
		CASE_REPEAT="$CASE_REPEAT" \
		CASE_VERBOSE="$CASE_VERBOSE" \
		CASE_SHA="$CASE_SHA" \
		DMSQ_SRC="${DMSQ_SRC:-/home/vcup/projects/dnsmasq}" \
		"$0"
}

case_result_env_skip() {
	echo "CASE_RESULT case=$CASE_NAME verdict=SKIP passed=0 failed=0 skipped=0 reason=no-userns sha256=$CASE_SHA runs=0 artifacts=-"
	exit 2
}

case_setup() {
	case_env_ok
	if [ -z "$CASE_ART" ]; then
		CASE_ART="${CASE_ARTIFACTS:-/tmp/dnsmasq-relay-${CASE_NAME}-$(date -u +%Y%m%dT%H%M%SZ)}"
	fi
	mkdir -p "$CASE_ART"
	CASE_ART="$(cd "$CASE_ART" && pwd -P)"
}

case_begin() {
	echo "CASE_BEGIN case=$CASE_NAME sha256=$CASE_SHA commit=$CASE_COMMIT ts=$(date -u +%Y-%m-%dT%H:%M:%SZ) repeat=$CASE_REPEAT"
}

# obs <k=v> ...
case_obs() { echo "OBS case=$CASE_NAME $*"; }

# check <name> <expect> <actual>
case_check() {
	local name="$1" expect="$2" actual="$3" verdict
	if [ "$expect" = "$actual" ]; then
		verdict=PASS
		CASE_PASS=$((CASE_PASS + 1))
	else
		verdict=FAIL
		CASE_FAIL=$((CASE_FAIL + 1))
	fi
	echo "CHECK case=$CASE_NAME name=$name expect=$expect actual=$actual verdict=$verdict"
}

# check_in <name> <allowed|a,b,c> <actual>
case_check_in() {
	local name="$1" allowed="$2" actual="$3" a v=PASS
	IFS=',' read -r -a _al <<<"$allowed"
	for a in "${_al[@]}"; do [ "$a" = "$actual" ] && v=PASS && break; v=FAIL; done
	[ "$v" = PASS ] && CASE_PASS=$((CASE_PASS + 1)) || CASE_FAIL=$((CASE_FAIL + 1))
	echo "CHECK case=$CASE_NAME name=$name expect=oneof:$allowed actual=$actual verdict=$v"
}

# check_match <name> <regex> <text>
case_check_match() {
	local name="$1" re="$2" text="$3" verdict
	if printf '%s' "$text" | grep -Eq -- "$re"; then
		verdict=PASS
		CASE_PASS=$((CASE_PASS + 1))
	else
		verdict=FAIL
		CASE_FAIL=$((CASE_FAIL + 1))
	fi
	echo "CHECK case=$CASE_NAME name=$name expect=~/$re/ actual=$(printf '%s' "$text" | head -c 300 | tr '\n' '|') verdict=$verdict"
}

case_skip() {
	local name="$1" why="${2:-}"
	CASE_SKIP=$((CASE_SKIP + 1))
	echo "CHECK case=$CASE_NAME name=$name expect=- actual=SKIPPED reason=$why verdict=SKIP"
}

case_end() {
	local verdict=PASS
	[ "$CASE_FAIL" -gt 0 ] && verdict=FAIL
	[ "$CASE_PASS" -eq 0 ] && [ "$CASE_FAIL" -eq 0 ] && verdict=SKIP
	echo "CASE_RESULT case=$CASE_NAME verdict=$verdict passed=$CASE_PASS failed=$CASE_FAIL skipped=$CASE_SKIP sha256=$CASE_SHA runs=$CASE_RUN artifacts=$CASE_ART"
	[ "$verdict" = FAIL ] && exit 1
	exit 0
}
