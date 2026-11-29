#!/usr/bin/env bash
# harness/dnsmasq/build-dnsmasq.sh
#
# 从只读挂载的 dnsmasq 源码树做**树外**构建，打印 sha256 与 --version。
# 不写源码树，不依赖任何本地克隆。
#
# 用法：
#   ./build-dnsmasq.sh [--profile <name>] [--out <dir>] [--jobs N] [--copts '<flags>']
#
# profile（可用 --list-profiles 查看）：
#   dhcpv4pxe  默认。DHCPv4 + DHCPv6 + TFTP + SCRIPT + NO_ID，PXE/iPXE 证据基线。
#   minimal    不含 NO_ID 的最小 DHCP 组合，用于对照 NO_ID 的单独影响。
#   full       dhcpv4pxe + DNSSEC + conntrack，链接宿主 nettle/gmp/conntrack。
#   custom     配合 --copts 使用，不校验哈希。
#
# 产物落在 ${OUT:-/tmp/dmsq-build}（可丢弃目录），仓库内只保留本脚本与记录。
set -eu

LC_ALL=C
TZ=UTC
export LC_ALL TZ

SELF_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/common.sh
. "$SELF_DIR/lib/common.sh"

DMSQ_SRC="${DMSQ_SRC:-/home/vcup/projects/dnsmasq}"

PROFILE="dhcpv4pxe"
OUT="${OUT:-/tmp/dmsq-build}"
JOBS="$(nproc 2>/dev/null || echo 4)"
CUSTOM_COPTS=""

# ------------------------------------------------------------------ profile 表

# 每个 profile：COPTS | 期望 sha256 | 期望字节数（空=不校验）
profile_copts() {
	case "$1" in
		dhcpv4pxe)
			printf '%s\n' '-DHAVE_DHCP -DHAVE_DHCP6 -DHAVE_TFTP -DHAVE_SCRIPT -DHAVE_LINUX_NETWORK -DNO_ID'
			;;
		minimal)
			printf '%s\n' '-DHAVE_DHCP -DHAVE_TFTP -DHAVE_DHCP6'
			;;
		full)
			printf '%s\n' '-DHAVE_DHCP -DHAVE_DHCP6 -DHAVE_TFTP -DHAVE_SCRIPT -DHAVE_AUTH -DHAVE_IPSET -DHAVE_DUMPFILE -DHAVE_LINUX_NETWORK -DNO_ID -DHAVE_DNSSEC -DHAVE_CONNTRACK'
			;;
		*)
			return 1
			;;
	esac
}

profile_sha256() {
	case "$1" in
		dhcpv4pxe) printf '%s\n' '123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca' ;;
		minimal)   printf '%s\n' '49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49' ;;
		full)      printf '%s\n' 'b8a3032fe38f15043708fa45941614ecf68d78c5c656a60db28db4d1edf34505' ;;
		*)         printf '\n' ;;
	esac
}

profile_size() {
	case "$1" in
		dhcpv4pxe) printf '%s\n' '497696' ;;
		minimal)   printf '%s\n' '497904' ;;
		full)      printf '%s\n' '551920' ;;
		*)         printf '\n' ;;
	esac
}

usage() {
	cat >&2 <<'EOF'
用法：build-dnsmasq.sh [选项]

  --profile <name>   构建预置 profile（默认 dhcpv4pxe）
  --out <dir>        产物目录（默认 /tmp/dmsq-build）
  --jobs <N>         并行度（默认 nproc）
  --copts '<flags>'  自定义 COPTS，隐含 --profile custom
  --list-profiles    列出预置 profile
  --no-verify        不校验期望哈希
  -h, --help         本帮助

环境变量：
  DMSQ_SRC   只读源码树（默认 /home/vcup/projects/dnsmasq）
  OUT        同 --out
EOF
}

list_profiles() {
	printf '%-12s %-8s %s\n' "PROFILE" "BYTES" "SHA256"
	local p
	for p in dhcpv4pxe minimal full; do
		printf '%-12s %-8s %s\n' "$p" "$(profile_size "$p")" "$(profile_sha256 "$p")"
	done
}

VERIFY=1

while [ $# -gt 0 ]; do
	case "$1" in
		--profile)      PROFILE="${2:?--profile 需要参数}"; shift 2 ;;
		--profile=*)    PROFILE="${1#*=}"; shift ;;
		--out)          OUT="${2:?--out 需要参数}"; shift 2 ;;
		--out=*)        OUT="${1#*=}"; shift ;;
		--jobs)         JOBS="${2:?--jobs 需要参数}"; shift 2 ;;
		--jobs=*)       JOBS="${1#*=}"; shift ;;
		--copts)        CUSTOM_COPTS="${2-}"; PROFILE=custom; shift 2 ;;
		--copts=*)      CUSTOM_COPTS="${1#*=}"; PROFILE=custom; shift ;;
		--list-profiles) list_profiles; exit 0 ;;
		--no-verify)    VERIFY=0; shift ;;
		-h|--help)      usage; exit 0 ;;
		*)              usage; dmsq_die "未知参数：$1" ;;
	esac
done

if [ "$PROFILE" = "custom" ]; then
	[ -n "$CUSTOM_COPTS" ] || dmsq_die "--profile custom 需要同时给 --copts"
	COPTS="$CUSTOM_COPTS"
else
	COPTS="$(profile_copts "$PROFILE")" || dmsq_die "未知 profile：$PROFILE（用 --list-profiles 查看）"
fi

# ------------------------------------------------------------------ 前置检查

[ -d "$DMSQ_SRC" ] || dmsq_die "源码树不存在：$DMSQ_SRC"
[ -f "$DMSQ_SRC/Makefile" ] || dmsq_die "源码树缺 Makefile：$DMSQ_SRC"
dmsq_have make || dmsq_die "缺少 make"
dmsq_have gcc || dmsq_die "缺少 gcc"

# 只读挂载声明与实测校验
if [ -w "$DMSQ_SRC" ]; then
	dmsq_warn "源码树可写（$DMSQ_SRC）；本脚本仍然只做树外构建，不会写入源码"
fi

# 拒绝把产物写进源码树
dmsq_refuse_source_write "$OUT"

mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd -P)"
dmsq_refuse_source_write "$OUT"

# 记录源码身份（可追溯性）
git_rev="unknown"
git_desc="unknown"
git_dirty="unknown"
if dmsq_have git && git -C "$DMSQ_SRC" rev-parse --git-dir >/dev/null 2>&1; then
	git_rev="$(git -C "$DMSQ_SRC" rev-parse HEAD 2>/dev/null || echo unknown)"
	git_desc="$(git -C "$DMSQ_SRC" describe --tags 2>/dev/null || echo unknown)"
	if [ -n "$(git -C "$DMSQ_SRC" status --porcelain 2>/dev/null)" ]; then
		git_dirty="dirty"
	else
		git_dirty="clean"
	fi
fi

printf '========================================\n' >&2
printf 'dnsmasq harness build\n' >&2
printf '  profile : %s\n' "$PROFILE" >&2
printf '  source  : %s\n' "$DMSQ_SRC" >&2
printf '  commit  : %s\n' "$git_rev" >&2
printf '  describe: %s (%s)\n' "$git_desc" "$git_dirty" >&2
printf '  out     : %s\n' "$OUT" >&2
printf '  COPTS   : %s\n' "$COPTS" >&2
printf '  jobs    : %s\n' "$JOBS" >&2
printf '========================================\n' >&2

dmsq_env_report "$OUT/env.txt"
printf 'COPTS=%s\n' "$COPTS" >"$OUT/recipe.txt"
printf 'profile=%s\n' "$PROFILE" >>"$OUT/recipe.txt"
printf 'source=%s\ncommit=%s\ndescribe=%s\nworktree=%s\n' \
	"$DMSQ_SRC" "$git_rev" "$git_desc" "$git_dirty" >>"$OUT/recipe.txt"

# ------------------------------------------------------------------ 清理（保证可重复运行）

# 上次构建的 .o / .copts_* / 旧二进制必须清掉：Makefile 用 .copts_<md5> 做
# 编译选项缓存，残留对象会让 COPTS 切换后仍复用旧对象。
dmsq_info "清理产物目录（保留 tmp/ 与记录文件）"
find "$OUT" -mindepth 1 -maxdepth 1 \
	! -name 'env.txt' ! -name 'recipe.txt' \
	-exec rm -rf {} +

# ------------------------------------------------------------------ 构建

dmsq_info "开始树外构建（不写源码树）"
build_start=$(date +%s)

if ! make -f "$DMSQ_SRC/Makefile" \
		top="$DMSQ_SRC" BUILDDIR="$OUT" \
		all COPTS="$COPTS" -j"$JOBS" \
		>"$OUT/build.log" 2>&1; then
	tail -40 "$OUT/build.log" >&2 || true
	dmsq_die "构建失败，完整日志：$OUT/build.log"
fi

build_secs=$(( $(date +%s) - build_start ))
BIN="$OUT/dnsmasq"
[ -f "$BIN" ] || dmsq_die "构建结束但产物不存在：$BIN"

# ------------------------------------------------------------------ 报告

sha="$(sha256sum "$BIN" | cut -d' ' -f1)"
size="$(stat -c%s "$BIN")"
version_line="$("$BIN" --version 2>/dev/null | head -1 || true)"
options_line="$("$BIN" --version 2>/dev/null | grep -m1 '^Compile time options:' || true)"

{
	echo "artifact=$BIN"
	echo "sha256=$sha"
	echo "bytes=$size"
	echo "build_seconds=$build_secs"
	echo "$version_line"
	echo "$options_line"
} >"$OUT/result.txt"

dmsq_ok "构建完成，用时 ${build_secs}s"
printf 'sha256:   %s\n' "$sha"
printf 'bytes:    %s\n' "$size"
printf 'artifact: %s\n' "$BIN"
printf '%s\n' "$version_line"
printf '%s\n' "$options_line"

# ------------------------------------------------------------------ 校验

if [ "$VERIFY" = "1" ] && [ "$PROFILE" != "custom" ]; then
	expect_sha="$(profile_sha256 "$PROFILE")"
	expect_size="$(profile_size "$PROFILE")"
	if [ -n "$expect_sha" ]; then
		if [ "$sha" != "$expect_sha" ] || [ "$size" != "$expect_size" ]; then
			dmsq_warn "哈希与预置记录不一致："
			printf '  期望 %s / %s 字节\n' "$expect_sha" "$expect_size" >&2
			printf '  实际 %s / %s 字节\n' "$sha" "$size" >&2
			printf '  常见原因：编译器版本、CFLAGS 环境、宿主库版本（full profile）不同。\n' >&2
			printf '  记录见 %s\n' "$OUT/result.txt" >&2
			exit 2
		fi
		dmsq_ok "哈希校验通过：$sha"
	fi
fi

exit 0
