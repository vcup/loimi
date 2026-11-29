#!/usr/bin/env bash
# harness/dnsmasq/cases/matrix.sh
#
# 来源：/home/vcup/projects/loimi/.scratch/matrix.sh（实验记录期脚本）
# 迁移原因：原脚本把 DM 硬编码为 .scratch/extra-src/dnsmasq 的克隆二进制，
#   并把中间产物写到 /tmp/dmM。克隆与 /tmp 临时目录都不能作为证据来源
#   （见 harness/dnsmasq/README.md §0/§6），故改为：
#     - DM 默认取 build-dnsmasq.sh 的树外构建产物（只读挂载的源码树）；
#     - 结果统一落 ${OUT}，脚本不写源码树；
#     - 隔离与清理由 cases/lib/case-net.sh 统一处理。
# 结论未改：用例 A–F、配置、客户端参数与判据均与原脚本逐项一致。
#
# 测什么：PXE 启动载荷到底以哪个字段到达客户端。
#   A 传统 arch0，option 55 含 67     B arch0，55 不含 67     C arch0，无 option 55
#   D UEFI arch6，55 含 67            E tag:ipxe 命中（发 175） F 同一配置下的非 iPXE 客户端
#
# 用法：
#   ./matrix.sh                    # 自动进 userns，自动构建/复用二进制
#   DM=/path/to/dnsmasq ./matrix.sh
#   OUT=/tmp/my-run ./matrix.sh    # 指定结果目录（默认 /tmp/loimi-dnsmasq-cases/<ts>-matrix）
#
# 证据边界：合成 DISCOVER/REQUEST，不是真实 PXE 固件（README.md §0）。
set -u

CASE_DIR="$(cd "$(dirname "$0")" && pwd -P)"
# shellcheck source=lib/case-net.sh
. "$CASE_DIR/lib/case-net.sh"

case_reexec_in_userns "$0" "$@"
case_init_out matrix
case_resolve_dm
dmsq_install_cleanup_trap

SRV_IF="veth-s"
CLI_IF="veth-c"
SRV_ADDR="192.168.50.1/24"

case_veth_pair "$SRV_IF" "$CLI_IF" "$SRV_ADDR" || dmsq_die "建 veth 失败"

# 用法：run_case <name> <conf_extra> <probe 参数...>
# 每个用例：写配置 → 起一个 dnsmasq → 发一条 DISCOVER → 过滤出启动相关字段。
# 原始输出落 $W/<slug>.probe.txt 与 $W/<slug>.dnsmasq.log，过滤视图同时写 summary。
run_case() {
	local name="$1"
	shift
	local conf_extra="$1"
	shift
	local slug
	slug="$(printf '%s' "$name" | tr -c 'a-zA-Z0-9' '_')"

	cat >"$W/$slug.conf" <<CONF
port=0
interface=$SRV_IF
bind-interfaces
dhcp-range=192.168.50.100,192.168.50.200,255.255.255.0,1h
dhcp-leasefile=$W/$slug.leases
no-ping
log-dhcp
$conf_extra
CONF

	local pid
	case_start_srv "$W/$slug.conf" "$W/$slug.dnsmasq.log"
	pid=$CASE_SRV_PID
	case_wait_ready "$pid" "$W/$slug.dnsmasq.log" 10

	echo "----- $name -----" | tee "$W/$slug.summary.txt"
	python3 "$PROBE" --iface "$CLI_IF" "$@" --timeout 2.0 >"$W/$slug.probe.txt" 2>&1
	grep -E "message-type|file \(BOOTP\)|siaddr|^ +67 |^ +66 |^ +93 |NO REPLY|ASSERT" \
		"$W/$slug.probe.txt" | tee -a "$W/$slug.summary.txt"
	# 原文用 `probe | grep -E`；此处留存完整探针输出以免过滤掉证据。
	case_stop_srv "$pid"
	return 0
}

# A: client requests 67 explicitly (classic PXE)
run_case "A legacy arch0, PRI includes 67" "dhcp-boot=undionly.kpxe" \
	--mac 52:54:00:01:00:01 --arch 0 --request-options "1,3,6,67"

# B: client does NOT request 67 (some firmware/PRI lists omit it)
run_case "B legacy arch0, PRI omits 67" "dhcp-boot=undionly.kpxe" \
	--mac 52:54:00:01:00:02 --arch 0 --request-options "1,3,6"

# C: client sends NO option 55 at all
run_case "C legacy arch0, no option 55" "dhcp-boot=undionly.kpxe" \
	--mac 52:54:00:01:00:03 --arch 0 --request-options ""

# D: UEFI arch6
run_case "D UEFI arch6, PRI includes 67" "dhcp-boot=ipxe.efi" \
	--mac 52:54:00:01:00:04 --arch 6 --request-options "1,3,6,67"

# E: tag:ipxe -> http script
run_case "E iPXE user-class, tag ipxe" "dhcp-match=set:ipxe,175
dhcp-boot=tag:ipxe,http://192.168.50.1/boot.ipxe
dhcp-boot=undionly.kpxe" \
	--mac 52:54:00:01:00:05 --user-class "iPXE" --request-options "1,3,6,67"

# F: same tag config, NON-ipxe client (must fall back to undionly.kpxe)
run_case "F legacy arch0 under tag:ipxe config" "dhcp-match=set:ipxe,175
dhcp-boot=tag:ipxe,http://192.168.50.1/boot.ipxe
dhcp-boot=undionly.kpxe" \
	--mac 52:54:00:01:00:06 --arch 0 --request-options "1,3,6,67"

echo "MATRIX_RESULT cases=6 out=$OUT"
