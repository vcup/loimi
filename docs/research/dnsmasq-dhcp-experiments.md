# dnsmasq DHCP/PXE/启动链隔离实验记录

> **迁移说明。** 本文件由 `.scratch/DHCP-EXPERIMENTS.md` 迁入 `docs/research/`，
> 迁移只改**证据锚定与路径**：结论、限定、修订说明与"初版错误"记录一律保留原文。
> 被测二进制改由 [`harness/dnsmasq/build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>)
> 从**只读挂载**的源码树做树外构建（`/home/vcup/projects/dnsmasq`，commit `cf08eee`），
> 场景脚本迁入 [`harness/dnsmasq/cases/`](</home/vcup/projects/loimi/harness/dnsmasq/cases>)。
> 迁移后复跑得到的哈希与迁移前一致（`dhcpv4pxe` =
> `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca`，497696 字节）。
> 因此本文件不再引用任何本地克隆副本，也不把一次性临时目录里的脚本当作可复现资产。
> 证据边界与一次跑通的复现命令见
> [`harness/dnsmasq/README.md`](</home/vcup/projects/loimi/harness/dnsmasq/README.md>)。

Status: **experiment record only.** Nothing here is a Loimi reproduction or a
Loimi bug report. The Loimi repository contains no program implementation
outside that experiment workspace (see §1), so no Loimi code path exists to
fail. All results below concern **dnsmasq**, a read-only reference checkout,
executed in an isolated user namespace.

## 1. Loimi has no runnable DHCP path

Verified 2026-11-25 UTC on `/home/vcup/projects/loimi`, **excluding the
experiment workspace** (which held a full dnsmasq source copy and would
otherwise contaminate the count; that workspace is `.scratch/`, now superseded
by `harness/dnsmasq/`, see §3):

```
find . -path ./.git -prune -o -path ./.scratch -prune -o -type f \
     ! -name '*.md' -print | wc -l                                    -> 0
find . -path ./.git -prune -o -path ./.scratch -prune -o -type f \
     \( -name '*.rs' -o -name '*.toml' -o -name '*.c' -o -name '*.go' \
        -o -name Makefile -o -name '*.lock' \) -print | wc -l         -> 0
```

Without the `-path ./.scratch -prune` term the same command returns **261** files
— all of them that dnsmasq source copy and its `.git`. That is why the
exclusion is stated explicitly here. The count is unchanged from the run above;
it is quoted as measured, not recomputed. `harness/dnsmasq/**` (the current
evidence tooling) postdates this measurement and is not part of the product
implementation either — if the count is ever recomputed, prune `./harness` in
the same way and say so.

Tree is otherwise Markdown only (47 files under `docs/**` and the root, several
added by teammates during this session). `git log` reports
`fatal: your current branch 'main' does not have any commits yet`; every file is
an added index entry plus three untracked files (`ROADMAP.md`,
`docs/research/ipxe-dhcp-integration.md`, `docs/research/dnsmasq-capability-map.md`).
README self-describes as design/documentation stage with no implementation started.

**Consequence: no red loop can be built against a Loimi symptom.** Nothing in
this file should be cited as evidence that Loimi misbehaves.

## 2. Reference trees: integrity

| tree | HEAD | `git status --short` |
| --- | --- | --- |
| `dnsmasq` | `cf08eee` (2.93test4-11-gcf08eee) | clean — untouched |
| `landscape` | `22ae6ad9` | 2 untracked files, both pre-existing (`reorder-landscape-dae-tc.sh`, `disable-landscape-dae-tc.sh`, mtime 2026-11-23, before this session) |
| `dae` | `460cec7` | clean — untouched |

The dnsmasq build is **out-of-tree** from the read-only mount:
`make -f "$DMSQ_SRC/Makefile" top="$DMSQ_SRC" BUILDDIR="$OUT"`, run by
[`harness/dnsmasq/build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>).
`/home/vcup/projects/dnsmasq` still has no `.o` files and no binary — the only
difference from the original wording is that no mutable copy is involved, so
the artifact's commit, COPTS and worktree state are recorded next to the hash
in `result.txt` / `recipe.txt`.

## 3. Exact artifact paths

| artifact | path | sha256 / note |
| --- | --- | --- |
| dnsmasq build source | `/home/vcup/projects/dnsmasq`（只读挂载，`cf08eee`，worktree clean） | 树外构建：`build-dnsmasq.sh --profile dhcpv4pxe` |
| dnsmasq binary | `/tmp/dmsq-build/dnsmasq`（`build-dnsmasq.sh` 默认产物，可丢弃） | `123ea6d6…c60cca`, 497696 bytes |
| wire-level probe client | [`harness/dnsmasq/cases/dhcp-probe.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcp-probe.py>) | 迁移自原探针，原文件 SHA256 前缀 `84cc5df5…f88f593`；迁移只加文件头 |
| two-server determinism loop | [`harness/dnsmasq/cases/matrix10.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/matrix10.sh>) + [`probe-matrix10-loop.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/probe-matrix10-loop.py>) | 循环客户端原为脚本内 heredoc，迁移时拆成独立文件以便复用同一探针 |
| scenario scripts | [`harness/dnsmasq/cases/`](</home/vcup/projects/loimi/harness/dnsmasq/cases>)：`matrix.sh`、`matrix2.sh`、`matrix3.sh`、`matrix8.sh`、`matrix9.sh`、`probe-timing.sh`、`probe4011.sh`、`probe4011b.sh` | 全部改为参数化 `DM`，结果落 `${OUT}` |
| raw dnsmasq logs per run | `${OUT}/work/*.log`（`OUT` 默认 `/tmp/loimi-dnsmasq-cases/<UTC 时间戳>-<case>`） | 可丢弃（tmpfs），用脚本重建 |

None of these are existing user files; all are repository scripts or discardable
artifacts. Build command used:

```
make -j$(nproc) all COPTS="-DHAVE_DHCP -DHAVE_DHCP6 -DHAVE_TFTP -DHAVE_SCRIPT -DHAVE_LINUX_NETWORK -DNO_ID"
```

Compiled features confirmed by `--version`: `DHCP DHCPv6 TFTP`, `no-DNSSEC`, `no-IDN`.

## 4. How the loop runs, and its environment limits

```
cd harness/dnsmasq/cases
./matrix10.sh
```

脚本自己完成三件事：DM 缺失时按 `CASE_PROFILE` 树外构建、未在隔离内则
`unshare -Urn --map-root-user` 重新执行、退出时统一清理所有后台进程。
调用方不必手写 `unshare` 前缀。

Creates `veth-s`/`veth-c` inside an unprivileged user+net namespace, starts one
or two dnsmasq instances bound to `veth-s`, and drives real DHCPDISCOVER /
DHCPREQUEST frames from `veth-c` over `AF_PACKET`.

Limits found (all environmental, not product behaviour):

- **`ip netns add` specifically fails, but multiple netns are reachable.**
  `ip netns add ns-srv` fails with `mount --make-shared /var/run/netns:
  Operation not permitted`, because that helper wants to bind-mount a handle
  under `/var/run/netns`. That is a limitation of the *helper*, not of
  namespaces: a plain `unshare -n` child namespace works and is usable —
  verified inside `unshare -Urn` by creating a nested netns, seeing a fresh
  `lo`, and creating a `dummy` link in it. So multi-netns topologies were
  **possible** here; none of the experiments in this file actually used one.
  The consequence is about what was *built*, not what was *possible*: no
  experiment in this file exercises a cross-namespace path (host ↔ container,
  or two hosts), so dae's TC hook behaviour remains unverified — see the TC
  note below.
- **TC and BPF capability: partially usable, not what this file needed.**
  Inside `unshare -Urn`, `tc qdisc add dev … clsact` succeeds and a `matchall`
  filter can be attached, so classic TC plumbing is available. Loading a real
  BPF object needs `/sys/fs/bpf` (`mount --make-private /sys/fs/bpf` fails with
  `Operation not permitted`), and a direct `bpf()` map-create syscall returns
  `EPERM`. **No BPF program or map was loaded, so dae's TC/TCX/BPF datapath was
  not exercised at all.** Any statement about dae dropping DHCP/PXE packets
  stays a hypothesis; it was never tested in this harness.
- **dnsmasq must run with `-d`, and the reason is exactly `setgroups`.**
  This user namespace has `/proc/self/setgroups` = `deny`, so `setgroups(0, …)`
  returns `EPERM`. dnsmasq's privilege-drop block is guarded by
  `if (!option_bool(OPT_DEBUG) && getuid() == 0)` (`src/dnsmasq.c:739`) and calls
  `setgroups(0, &dummy)` / `setgid(...)` at `src/dnsmasq.c:746`; on failure it
  reports `failed to change group-id to nobody: Operation not permitted` and
  `_exit(0)`. `-d` (debug, `OPT_DEBUG`) skips that entire block, which is why the
  daemon starts under `-d` and not otherwise. Passing `-u root -g root` does
  **not** help, because the failing call is `setgroups`, not the uid/gid change.
  This is a **harness constraint**, not a dnsmasq defect.
- **Rust: a partial toolchain exists, but no working `rustc`.**
  A rustup-style install tree was present in that discarded working directory
  (created by another member's work in this session, not by this experiment;
  the directory was ephemeral, so it is described rather than cited):
  `rustup/toolchains/1.98.0-x86_64-unknown-linux-gnu/bin/`
  contains only `cargo` (40 MB), and `cargo/bin/` holds rustup proxy symlinks.
  The proxies fail with `error: could not create home directory: '/root/.rustup':
  Read-only file system`. My own earlier `rustup` attempt (logged in the same
  ephemeral directory, `EXIT=35`, TLS failure) installed nothing; there is no `~/.cargo` and no
  `~/.rustup`. So: **a partial install exists, but `rustc` is not available and
  no Rust code was compiled.** The Landscape unit tests at
  `landscape/src/lan_service/lan_dhcp4_server/server.rs#L921-L1023` remain
  **unexecuted**; Landscape stays static-only. I did not add or repair a
  toolchain.
- Port 4011 (PXE boot-server) is bound by dnsmasq and confirmed listening, but
  every attempt to obtain a reply on it failed from this probe. Cause **not
  established**; treated as an open gap, not a finding.

## 5. Established protocol results (dnsmasq, real packets)

### 5.1 Boot payload delivery is correct and intentional

Run: `cd harness/dnsmasq/cases && ./matrix.sh`（迁移后复跑 1 次，A–F 与下表一致）

| case | client | header `file` | option 67 | siaddr |
| --- | --- | --- | --- | --- |
| A | arch 0, option 55 includes 67 | empty | `undionly.kpxe\0` | set |
| B | arch 0, option 55 omits 67 | `undionly.kpxe` | absent | set |
| C | arch 0, no option 55 | `undionly.kpxe` | absent | set |
| D | UEFI arch 6, 55 includes 67 | empty | `ipxe.efi\0` | set |

The header-field ↔ option-67 switch and the trailing NUL are both deliberate. In
the `do_options` boot block, `boot->file` is emitted as option 67 via
`option_put_string(mess, end, OPTION_FILENAME, boot->file, 1)`
(`src/rfc2131.c:2693`) when the client lists `OPTION_FILENAME` in option 55, and
falls back to `safe_strncpy((char *)mess->file, boot->file, …)`
(`src/rfc2131.c:2695`) otherwise; the trailing `1` is `null_term`. The enclosing
comment at `src/rfc2131.c:2674` states *"Some PXE ROMs have bugs (surprise!) and
need zero-terminated names, so we always send those."* (An earlier draft cited
`rfc2131.c` without line numbers, and §8.2's `handle_encap` discussion sits at
`rfc2131.c:2933` — a different code path.) **Not a bug.** Recorded because
case B/C is exactly where a hand-rolled implementation would be tempted to drop
the bootfile.

### 5.2 iPXE chainload branching keys on option 175, not option 77

Run: `cd harness/dnsmasq/cases && ./matrix2.sh` (config `dhcp-match=set:ipxe,175`；迁移后复跑 1 次，G1–G3 与下表一致)

| client | option 67 returned |
| --- | --- |
| sends option 175 (real iPXE) | `http://192.168.50.1/boot.ipxe` |
| user-class `iPXE`, **no** option 175 | `undionly.kpxe` |
| plain legacy arch 0 | `undionly.kpxe` |

Correct per the iPXE DHCP guidance, but a **live configuration trap**: matching on
user-class instead of option 175 silently yields the legacy chainload file and an
iPXE boot loop. Worth an explicit leaf and diagnostic in the Loimi design.

### 5.3 ProxyDHCP: only PXE clients served, no lease assigned

Run: `cd harness/dnsmasq/cases && ./matrix3.sh` (`dhcp-range=192.168.50.0,proxy`；迁移后复跑 1 次，H1–H3 与下三条一致)

- PXE client (option 60 `PXEClient`, arch 0): reply with `yiaddr=0.0.0.0` and
  option 43 carrying the boot menu — boot info **without** an address, as required.
- Non-PXE client (no option 60): **no reply at all**.
- UEFI arch 6: reply but **no option 43**, `siaddr` set — dnsmasq redirects UEFI
  clients to the port-4011 second exchange. It has no bootfile in phase 1 by design.

### 5.4 Two DHCP servers on one interface with a *shared* server identifier: contradictory NAK + ACK

Scope this narrowly: it demonstrates **one specific configuration**, not a
general law about DHCP servers.

This is the closest reproducible analogue of the *user-reported* condition in
`docs/requirements.md:9` — "Landscape and dae co-deployed, conflict not yet
localised" — reduced to wire behaviour of two servers sharing one L2 segment.
**It is a dnsmasq-in-harness result, not a diagnosis of the user's deployment.**

Run: `cd harness/dnsmasq/cases && ./matrix10.sh` (20 iterations；迁移后复跑 1 次，20/20 与下段一致)

```
runs=20
  offer1             0    0.0%
  offer2            20  100.0%
  ack               20  100.0%
  nak               20  100.0%
  contradiction     20  100.0%
  ack_only           0    0.0%
  nak_only           0    0.0%
```

**The configuration under test** (this matters — it is not "any two servers"):

- both instances bound to the same interface `veth-s`, so both derive their
  server identifier from the same interface address. `server_id()`
  (`src/rfc2131.c:1875`) returns `context->local`, i.e. the interface address,
  when there is no explicit override; the harness gave the interface a single
  address `192.168.50.1`.
- the two address pools are **disjoint** (`…100-120` vs `…150-180`), so an
  address offered by one is by construction not available to the other.

What was observed, in that configuration:

1. One DISCOVER receives **two** OFFERs; both carry `option 54 = 192.168.50.1`
   (observed `yiaddr` `192.168.50.177` and `192.168.50.109`).
2. RFC 2131 §4.3.2 makes the client choose, and the server identifier is its only
   discriminator. With both identifiers identical the client's REQUEST cannot
   express which server it accepted.
3. Both servers act on the REQUEST for `192.168.50.177`:
   - server 1 → `DHCPNAK … "address not available"` (`option 56`)
   - server 2 → `DHCPACK` for `192.168.50.177`

The 100% rate is a property of *this* setup: the answer is fully determined by
the config, so there is no timing race to lose. It is **not** evidence that two
DHCP servers on one segment generally conflict.

**How far the causal claim goes — deliberately limited.** The explanation above
(shared server identifier ⇒ the client cannot discriminate ⇒ one server must
object) is consistent with the packets and with the source, but it was **not
isolated as an experimental variable**: the contrast case — two servers on the
same segment with *distinct* server identifiers — was never run in this harness.
Until it is, "shared server identifier is the operative cause" remains a
source-supported hypothesis rather than a demonstrated one, and I make no claim
that causal control here is complete. Two further untested variables would also
have to be varied to state a rule: whether the pools overlap, and whether the
two servers would otherwise both answer the same REQUEST.

Checks that would actually discriminate, on a real deployment: whether more than
one process assigns addresses on the segment, and whether their server
identifiers differ. Note that two servers *can* be configured deliberately with
distinct identifiers and non-overlapping pools; this experiment says nothing
about whether that arrangement is safe, only that it was not tested.

> **迁移注记（本轮补充，不改上文结论）。** 上述对照现在有仓库用例。
> `./matrix10.sh --distinct-id` 用 bridge + 三对 veth 让两个实例各持一个接口地址
> （`192.168.50.1` / `192.168.50.2`），8 轮得到 `offer2 8/8、ack 8/8、nak 0/8`——
> 两个 OFFER 的 option 54 可区分时未出现 NAK+ACK 矛盾。该对照此前只以临时探针形式
> 存在于能力版图 §3.9，现在可复现。它仍只比较两种配置，**不足以**证明 server
> identifier 是必要条件；池重叠变体仍未测。另注：`matrix8.sh` 看似"不同 server-id"
> （同一接口加了 `.1` 与 `.2` 两个地址），实测两个 OFFER 的 option 54 都是
> `192.168.50.1`，因此它**不是**有效对照。


### 5.5 Latency observation

A DISCOVER reply is delayed by roughly 3 s when ping-based address-conflict
detection is active. **Measured by A/B, not inferred**: the same client, same
fresh pool, alternating only the `no-ping` config line, gave
`3.00 s` (default) / `0.00 s` (`no-ping`) / `3.00 s` (default again).

The code attribution is narrower than "PING_WAIT is the 3 s". What the source
shows is: `do_icmp_ping()` (`src/dhcp.c:769`) is consulted during address
allocation and, unless `OPT_NO_PING` or a loopback interface short-circuits it,
calls `icmp_ping(addr)`; the wait constant is `PING_WAIT 3` (`src/config.h:42`),
used at `src/dnsmasq.c:2419` as `delay_dhcp(dnsmasq_time(), PING_WAIT, …)`.
The measured "0.00 s" in the `no-ping` arm is what identifies the ping path as
the dominant term; I did not instrument which of the several allocation branches
was taken.

> **迁移注记（本轮复跑，不改上文结论）。** 迁移后用 `./probe-timing.sh` 复跑两臂各
> 3 次（每轮重启实例并清空租约，保持"同一客户端、同一空池"前提）：`default` 臂
> `3003.3 / 3007.2 / 3003.8 ms`，`no-ping` 臂 `0.2 / 0.3 / 0.3 ms`，
> 与 `3.004 s / 0.000 s` 的量级一致。复跑同时暴露一个**测量前提**：不重启实例时，
> 同一 MAC 的第 2、3 次 DISCOVER 因命中已有租约而降到 0.3 ms——`probe-timing.sh`
> 已据此改为每轮重启并在脚本内注明原因。 The delay lengthens this harness's loop and is a *plausible*
amplifier of PXE timeout symptoms, but it is not linked to the user's site and
its magnitude in a real topology (where ARP is already warm, or where the
address is cached for `PING_CACHE_TIME = 30`) is untested.

## 6. What is NOT established

- No Loimi behaviour was observed — there is no Loimi program (§1).
- The user's actual deployment version, config, topology and logs were never
  available; §5.4 is an analogue of **one specific configuration** built in
  isolation, not their incident, and its causal variable was not isolated (§5.4).
- dae's TC/TCX/BPF drop path was **not exercised**. TC qdisc/filter plumbing does
  work in the userns and child netns are available (§4), so this is a gap in
  *what was built here*, not a claimed impossibility.
- Landscape's DHCP unit tests were not run — a partial rustup tree exists but has
  no usable `rustc` (§4). Landscape stays static-only.
- The port-4011 UEFI ProxyDHCP second exchange did not complete in this harness.
- Whether real PXE firmware fails on the §5.4 NAK+ACK sequence is **inferred from
  RFC 2131 client behaviour, not observed on hardware.**

## 7. Suggested next steps (not executed)

1. Run the missing contrast case for §5.4: two servers on the same segment with
   **distinct** server identifiers, and a second variant with overlapping pools.
   Without it the shared-identifier explanation stays a hypothesis, not a cause.
2. Resolve §5.4 against the real deployment with two concrete checks: whether more
   than one process assigns addresses on the LAN segment, and whether their server
   identifiers are distinct. That turns the analogue into a diagnosis or eliminates it.
3. Note that a single-address-owner rule and a "two OFFERs / NAK+ACK on one xid"
   diagnostic now **exist** in the design as
   [`docs/models/network/design.md` NET-V17](</home/vcup/projects/loimi/docs/models/network/design.md#L238>)
   (row `NET-V17 / L-LAN-01、L-LAN-03`), describing exactly this NAK+ACK and
   dual-OFFER observation. So the earlier "currently absent" remark is stale; what
   remains open is the *executable* vector, not the contract text.
4. Cover the §5.2 option-175-vs-option-77 trap and the §5.1 B/C branch as named
   acceptance vectors; both are silent-misconfiguration classes.

---

# 8. §3.6 `--dhcp-option-pxe` pxemode — isolated wire experiment

Requested follow-up to the research note
[`docs/research/dnsmasq-capability-map.md`](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)
§3.6, where the item is explicitly **U** ("awaiting a packet-level A/B capture of
non-PXE client + option 55 requesting the outer encapsulation number + tag
match"). This section supplies that capture. It tests dnsmasq only; Loimi still
has no program implementation (§1), so nothing here is a Loimi result.

## 8.1 Dedicated artifact (new file, nothing overwritten)

| item | value |
| --- | --- |
| experiment | [`harness/dnsmasq/cases/pxemode-encap-experiment.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/pxemode-encap-experiment.py>)（迁移自原 `.scratch` 脚本；原文件 sha256 `5f804673caec01e0e454d01a0fcaf3d971c31f258624e1bf3e6dfc7db4eae4da`，迁移只加文件头与路径参数化） |
| binary under test | `build-dnsmasq.sh --profile dhcpv4pxe` 的树外构建产物 `/tmp/dmsq-build/dnsmasq`, sha256 `123ea6d6…c60cca` (unchanged; `2.93test4-11-gcf08eee`) |
| command | `cd harness/dnsmasq/cases && ./pxemode-encap-experiment.py`（脚本自动进 userns；`DM`/`OUT` 可覆盖） |
| runtime | ~40 s for 16 cases (0.85 s settle + one DISCOVER per case) |
| determinism | 3 consecutive runs, each `cases=16 mismatches=0 errors=0`（迁移后复跑 1 次，同样 16/16） |

Reuses [`harness/dnsmasq/cases/dhcp-probe.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcp-probe.py>)
as an importable module for packet build/parse. No pre-existing script was
overwritten; working state goes to `${OUT}/work/`
(default `/tmp/loimi-dnsmasq-cases/<UTC timestamp>-pxemode`).

Config families exercised (exact strings in the script):

```conf
# encap form
dhcp-option-pxe=encap:175,190,"pxe-only-encap"
# non-encap form
dhcp-option-pxe=193,"pxe-only-direct"
# tag-gated
dhcp-match=set:ipxe,175
dhcp-option-pxe=tag:ipxe,encap:175,190,"pxe-only-encap"
# plain control
dhcp-option=encap:175,190,"pxe-only-encap"
# the variable that turns out to matter
pxe-service=x86PC,"Boot",undionly.kpxe
```

## 8.2 Two corrections to the note's static model

The note's reading of the *call sites* is accurate, but two upstream facts it did
not account for control the outcome. Both were established by source reading
after the first two runs disagreed with my predictions:

**Correction 1 — `--dhcp-option-pxe` does not set `daemon->enable_pxe`.**
Only two assignments exist in `option.c`: line 4455 under `case LOPT_PXE_PROMT`
(`--pxe-prompt`) and line 4530 under `case LOPT_PXE_SERV` (`--pxe-service`).
`--dhcp-option-pxe` maps to `LOPT_PXE_OPT` and merely calls `parse_dhcp_opt`
with flag `DHOPT_PXE_OPT` (`option.c:4319`). Consequently, with
`--dhcp-option-pxe` used alone, `enable_pxe == 0`.

**Correction 2 — `pxearch` can never leave `-1` in that configuration.**
`pxearch` is declared `-1` (`rfc2131.c:84`) and assigned only at
`rfc2131.c:961`, which lies **inside** the `if (enable_pxe && is_pxe_client(...))`
block opened at `rfc2131.c:880`. Brace-depth analysis of the fixed source:

| construct | line | brace depth |
| --- | --- | --- |
| `if (… enable_pxe && is_pxe_client(…))` | 880 | 1 |
| `pxearch = option_uint(opt, 0, 2);` (option 93) | 961 | 3 |
| `do_options(...)` OFFER call | 1386 | 2 |
| `handle_encap(..., pxe_arch != 1)` | 2933 | 1 |

So option 93 alone never makes a client "PXE": `is_pxe_client()` matches
**option 60** against the PXE vendor class. Without option 60, or without
`--pxe-service`/`--pxe-prompt` in the config, `pxearch` stays `-1` and the two
suspect expressions collapse to constants:

- `handle_encap(..., pxe_arch != 1)` → `-1 != 1` → **true** → `pxemode = 1`
  → `pxe_ok()` **allows** pxe-only options.
- `option_filter(..., pxe_arch != -1)` → `-1 != -1` → **false** → `pxemode = 0`
  → pxe-only options **suppressed**.

That asymmetry between the encapsulated and non-encapsulated paths is the
mechanism the packets show, and §8.3 measures it directly. Unlike §5.4, here the
candidate variable **was** isolated: adding or removing `pxe-service` while
holding the client and the option config fixed flips the outcome (B7 vs C5, and
B5 vs C3), which is what makes the `enable_pxe` → `pxearch` → `pxemode` chain a
demonstrated cause rather than a plausible one.

## 8.3 Observations (16/16 as predicted, 3/3 runs)

Block 1 — `--dhcp-option-pxe` alone (`enable_pxe = 0`):

| id | client | option form | option 67/193 body | observed |
| --- | --- | --- | --- | --- |
| B1 | non-PXE, 55 requests outer 175 | `encap:175,190` | sub-190 `pxe-only-encap` | **PRESENT** |
| B2 | non-PXE, **no option 55 at all** | `encap:175,190` | sub-190 `pxe-only-encap` | **PRESENT** |
| B3 | non-PXE, 55 omits 175 | `encap:175,190` | — | ABSENT |
| B4 | PXE arch 0 + opt60, 55 has 175 | `encap:175,190` | sub-190 | PRESENT |
| B5 | PXE arch 1 + opt60, 55 has 175 | `encap:175,190` | sub-190 | PRESENT |
| B6 | non-PXE, 55 requests 193 | non-encap `193` | — | ABSENT |
| B7 | PXE arch 0 + opt60, 55 has 193 | non-encap `193` | — | ABSENT |
| B8 | tag `ipxe` **not** matched | `tag:ipxe,encap:…` | — | ABSENT |
| B9 | tag `ipxe` matched (sends opt 175) | `tag:ipxe,encap:…` | sub-190 | PRESENT |
| B10 | non-PXE, plain `dhcp-option=encap:` control | `encap:175,190` | sub-190 | PRESENT |

Block 2 — same options plus `pxe-service` (`enable_pxe = 1`):

| id | client | option form | observed |
| --- | --- | --- | --- |
| C1 | non-PXE, 55 requests 175 | `encap` | **PRESENT** |
| C2 | PXE arch 0 + opt60 | `encap` | PRESENT |
| C3 | **PXE arch 1 + opt60** | `encap` | **ABSENT** |
| C4 | PXE arch 2 + opt60 | `encap` | PRESENT |
| C5 | PXE arch 0 + opt60, 55 requests 193 | non-encap | PRESENT |
| C6 | non-PXE, 55 requests 193 | non-encap | ABSENT |

**Answer to the §3.6 open question:** yes — a `--dhcp-option-pxe=encap:…`
sub-option **is** emitted to a non-PXE client (B1, B2, C1), so on this build the
man page phrase "only sent in reply to PXE clients" does not hold for the
encapsulated form whenever the tag matches and either the client requests the
outer number or sends no option 55 at all. The latter case passes because
`in_list()` returns 1 for a NULL list — the guard is
`if (!list) return 1;` at `src/rfc2131.c:2250-2251` (line 2249 is the comment
"*If no requested options, send everything, not nothing.*"). The non-encapsulated
form obeys the doc (B6, C6) because the *correct* `pxe_arch != -1` is used there
(`src/rfc2131.c:2636`).

**A second, independent finding:** arch 1 (PC98) is a genuine false-negative.
C3 shows a real PXE client with a correct `PXEClient:Arch:00001` vendor class
getting **no** pxe-only option, because `pxe_arch != 1` is false exactly when
`pxe_arch == 1`. The note suspected a stale meaning for the literal `1`; the
packets show the literal is still behaviourally harmful for that one architecture.

## 8.4 Scope limits

- Single build: `2.93test4-11-gcf08eee`, compiled `no-DNSSEC no-nftset` (§3.7).
  Nothing here speaks to other versions; the two `enable_pxe` assignments and the
  `pxe_arch != 1` / `!= -1` pair were read only in this checkout.
- Client side is a synthetic frame generator, not a PXE ROM. That the bytes are
  what a ROM would consume is true; that any specific ROM then boots is untested.
- Only option 93 values 0–9 and only option-60 strings of the form
  `PXEClient:Arch:0000N:UNDI:003000` were used; other vendor-class spellings and
  `dhcp-pxe-vendor` overrides are untested.
- Still not observed: port 4011 second exchange (§5), TFTP transfer (§5), and any
  real firmware behaviour. `dhcp-range=…,proxy` was not involved in §8.
- Upstream status is untouched: no issue filed, no patch proposed, reference
  trees unmodified (`dnsmasq` and `dae` clean; Landscape shows only its two
  pre-existing untracked scripts from 2026-11-23).

## 8.5 Design consequences (for the Loimi DHCP boot contracts, not dnsmasq)

1. "PXE-only option" is not a single predicate. On this build the encapsulated
   and non-encapsulated paths disagree for every client whose architecture is not
   positively known, and the arch-1 case is wrong even when it is. A Loimi
   `BootDecision` should carry the **matched predicates and their results**
   explicitly (option 60 matched?, option 93 present and what value, tags matched)
   rather than a single `is_pxe` boolean; otherwise it will inherit a class of
   silent mistake that cannot be diagnosed from the reply alone.
2. The `enable_pxe` coupling is a design lesson worth recording: an "only for
   PXE" option configured **without** enabling the PXE machinery silently behaves
   as "always". Any Loimi config surface with `-pxe`-scoped options should either
   imply the PXE role or reject the config, and must be observable in a status view.
3. These are candidates for acceptance vectors: non-PXE + outer-number-in-55 +
   encap option; no-option-55 client; arch 1; tag-matched vs tag-unmatched. All
   four are cheap to assert on wire bytes.
