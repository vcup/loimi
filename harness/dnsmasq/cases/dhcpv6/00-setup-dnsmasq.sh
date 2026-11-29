#!/usr/bin/env bash
# harness/dnsmasq/cases/dhcpv6/00-setup-dnsmasq.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/dhcpv6-experiment/00-setup-dnsmasq.sh
#        （实验记录期脚本，用自己的 make 命令把只读 checkout 复制到 /tmp/vp 再编译）
# 迁移原因：原脚本 `cp -a $SRC $DST` 造一个可变副本再在副本里编译——那正是"本地克隆
#   作为证据来源"的形态：副本可被 `git clean`/`git checkout` 改动，产物也无法直接
#   追溯到只读挂载树。现在改为调用 harness 的 build-dnsmasq.sh 做**树外构建**
#   （`make -f <src>/Makefile top=<src> BUILDDIR=<out>`），源码树只读、产物在 /tmp。
# 结论未改：编译选项仍是本实验记录的 COPTS
#   -DHAVE_DHCP -DHAVE_TFTP -DHAVE_DHCP6      （不含 -DNO_ID）
#   即 build-dnsmasq.sh 的 profile=minimal，实测产出 sha256 49008f26…c0b49 / 497904 字节，
#   与记录 §1 的 DHCPv6 构建逐字节相同。
#
# 用法：
#   ./00-setup-dnsmasq.sh              # 构建到 /tmp/dmsq-build-min（可弃），打印身份
#   OUT_DIR=/tmp/x ./00-setup-dnsmasq.sh
#
# 注意：后续 10/20/30 脚本默认就用 ${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}/dnsmasq，
# 产物已存在时本脚本不重复构建。
set -eu

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=../lib/case-net.sh
. "$CASE_DIR/../lib/case-net.sh"

OUT_DIR="${OUT_DIR:-${DMSQ_BUILD_MIN:-/tmp/dmsq-build-min}}"

DMSQ_SRC="${DMSQ_SRC:-/home/vcup/projects/dnsmasq}"
[ -d "$DMSQ_SRC/src" ] || { echo "缺少只读源码树：$DMSQ_SRC" >&2; exit 1; }

echo "dnsmasq 树外构建（profile=minimal，源码 $DMSQ_SRC 只读）"
"$HARNESS_DIR/build-dnsmasq.sh" --profile minimal --out "$OUT_DIR"

echo
echo "验证记录中引用的 feature 串（应含 DHCP DHCPv6 / 不含 no-ID）："
"$OUT_DIR/dnsmasq" --version | head -2
echo
echo "built: $OUT_DIR/dnsmasq"
echo "sha256: $(sha256sum "$OUT_DIR/dnsmasq" | cut -d' ' -f1)"
