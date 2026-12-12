#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
//! LAN management wire models and the decisions this view may make.
//!
//! The gateway owns the LAN lifecycle: `loimi-core::lan::LanService` decides the
//! state word and the reason, and `crates/loimi/src/lan_api.rs` projects that
//! evidence without rewriting it. This client therefore makes **no** judgement
//! of its own about what is true:
//!
//! * `状态` reaches the screen exactly as the gateway produced it, and a word
//!   outside the LAN lifecycle vocabulary is shown as `未知` with the foreign
//!   value named next to it (never silently translated).
//! * A reason is shown verbatim; [`reason_note`] only *explains* a wire kind the
//!   UI knows, and answers `None` for anything else so no cause is invented.
//! * [`policy`] decides which lifecycle control may be offered. The one rule it
//!   enforces beyond the wire evidence is the design requirement that a slice in
//!   `需恢复` must never expose a "retry and it will work" entry: `start` is
//!   refused there by name, and only the release action (`stop`, whose result can
//!   still be `需恢复`) stays available.
//!
//! Every function here is pure so the host test target can decide the policy
//! without a browser, and the CSR view only renders the answer.

use crate::api::{ApiFailure, Contract};
use serde::{Deserialize, Serialize};

/// The three lifecycle words `LanService` can produce. They are L1 words from
/// the closed vocabulary in `docs/ui/data-contract.md` §R3; the UI adds none.
pub const LAN_STATES: [&str; 3] = ["运行中", "已停用", "需恢复"];
pub const LAN_RUNNING: &str = "运行中";
pub const LAN_STOPPED: &str = "已停用";
pub const LAN_RECOVERY: &str = "需恢复";
/// What the screen shows when the gateway's word is not one this view can read.
pub const LAN_UNKNOWN: &str = "未知";

/// Lease book counts. Every field is required on the wire: a partial summary is
/// a decoding failure, not a summary with invented zeros.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LeaseSummary {
    pub capacity: u64,
    pub offered: u64,
    pub bound: u64,
    pub quarantined: u64,
    pub free: u64,
}

/// DHCP frame counters. In-memory observations, never persisted by the gateway.
///
/// The field set is the gateway's own `DhcpCounters` (`crates/loimi-core/src/
/// lan/dhcp.rs`) and every field is required: `quarantined` counts DISCOVERs
/// dropped because the client is under an active quarantine. It is a *different*
/// fact from `naks` (a quarantined client's REQUEST) and neither is a lease
/// failure, so neither is folded into `lease_errors`. `silent` counts REQUESTs
/// the server deliberately did not answer — RFC 2131 §4.3.2 makes silence a
/// **MUST** for an INIT-REBOOT client it has no record of — and it is neither a
/// `nak` (the client was told) nor a `malformed` frame (the server did not fault),
/// so the three are shown apart. A counter this client does not know is a decoding
/// failure, not a number it may invent or drop.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DhcpCounters {
    pub discover: u64,
    pub request: u64,
    pub decline: u64,
    pub release: u64,
    pub offers: u64,
    pub acks: u64,
    pub naks: u64,
    pub other_server: u64,
    pub malformed: u64,
    pub lease_errors: u64,
    /// DISCOVERs dropped because the client is under an active quarantine.
    pub quarantined: u64,
    /// REQUESTs this server deliberately did not answer (RFC 2131 §4.3.2).
    pub silent: u64,
}

/// DNS forwarder counters.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DnsCounters {
    pub forwarded: u64,
    pub servfail: u64,
    pub rejected: u64,
    pub tcp_fallback: u64,
    pub timeout: u64,
}

/// NAT ownership as the gateway reports it: readback, not a claim.
///
/// The observation carries a **backend dimension**, and a reader must branch on
/// [`NatStatus::backend`] rather than on an empty string:
///
/// * `backend` is the backend that produced this observation (`none` on the
///   default build, `netfilter` only where the escape hatch was compiled in);
/// * `available_backends` is a fact about **this build**, not a guess about the
///   host: it always contains `none`, and `netfilter` only when the binary was
///   built with it;
/// * `table`/`chain`/`rule`/`nft_available` are **netfilter words**. A backend
///   that owns no nftables object reports an empty `table`/`chain` and
///   `nft_available = false` on purpose — the shape of the default `none`
///   profile, not evidence that NAT is unsupported or that a rule is missing.
///
/// Both fields are required. A status without them is a decoding failure, so the
/// page names an unknown shape instead of guessing a backend from empty strings.
///
/// `forwarding_owner` is a **third** fact beside the sysctl and `owned`, and it is
/// the one the sysctl cannot answer: `net.ipv4.ip_forward` is one value for the
/// whole network namespace, so `forwarding == "1"` says nothing about *who* set
/// it. The gateway keeps one ownership record per namespace
/// (`lan.forwarding_state_path`), and this field is the lease digest that record
/// names — `Some` when a record names an owner, `None` when this observation
/// yields no owner at all (no record, a pre-global record this build refuses, or
/// an unreadable record; the `reason` says which).
///
/// It is `Option` but **not** optional on the wire: the presence of the key is
/// required, because a decoder that defaulted it would let a gateway that cannot
/// read the record look exactly like one with no record. `Null` means "this
/// observation reports no owner"; an absent field is a shape this client does not
/// understand.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NatStatus {
    pub backend: String,
    pub available_backends: Vec<String>,
    pub state: String,
    pub table: String,
    pub chain: String,
    pub rule: Option<String>,
    pub forwarding: Option<String>,
    pub reason: String,
    pub owned: bool,
    pub nft_available: bool,
    #[serde(deserialize_with = "required_option")]
    pub forwarding_owner: Option<String>,
    /// The configured source-validation policy word: `rp_filter` or `off`.
    ///
    /// **What was asked for**, not what is in place. The two differ often enough to
    /// be the reason the next three fields exist: a configured `rp_filter` whose
    /// interface reads loose is a policy that protects nothing.
    pub source_validation: String,
    /// The interfaces this slice's epoch made strict.
    ///
    /// The *epoch's* set, not the configured one: an `off` slice names no
    /// interfaces and made none strict, so this is empty, while a configured
    /// `rp_filter` slice names its WAN ingress and lists exactly what it wrote.
    /// "Configured but empty" is the named gap `source_validation_unconfigured`,
    /// never a silent no-op.
    pub source_validation_interfaces: Vec<String>,
    /// True only when every interface of this epoch is **effectively** strict now.
    ///
    /// **The branch key.** The kernel's effective value is
    /// `max(conf.<if>, conf.all)`, so a per-interface `1` under a namespace-wide
    /// `2` is *not* strict — that override is exactly what this field reports and
    /// what the gateway refuses to start over. A view that branched on
    /// [`NatStatus::source_validation`] would report protection from a
    /// configuration word, the claim these fields exist to forbid.
    pub source_validation_strict: bool,
    /// Which observation produced the verdict: `source_validation_strict` /
    /// `_drift` / `_override` / `_unconfigured` / `_unreadable`, each followed by
    /// the evidence it rests on.
    ///
    /// The `off` policy has this field too, and its reason names the audit's `P0-A`
    /// reverse-path gap: silence is not an evidence form this product accepts, so
    /// "no validation" is *stated* rather than omitted.
    pub source_validation_reason: String,
}

/// Decodes an `Option<T>` whose **key must be present** even when the value is
/// `null`.
///
/// Plain `Option<T>` is the wrong decoder for a field whose absence is a shape
/// this client does not understand: serde maps a missing key to `None`, which
/// would silently collapse "the gateway did not report an owner" into "there is
/// no owner". Routing the field through `Option::<T>::deserialize` makes a
/// missing key a `missing field` error while `null` still decodes to `None`.
fn required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// The read-only plan projection. The lease file path is configuration, so it is
/// displayed as configuration and never as a path this client may write.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LanPlanView {
    pub interface: String,
    pub gateway: String,
    pub prefixlen: u8,
    pub lan_cidr: String,
    pub pool_start: String,
    pub pool_end: String,
    pub pool_capacity: u64,
    pub lease_seconds: u64,
    pub offer_seconds: u64,
    pub dns_listen: String,
    pub dns_upstreams: Vec<String>,
    pub masquerade: bool,
    /// The configured address-rewriting backend (`none` default, `netfilter`
    /// escape hatch). It says what was **asked for**; whether this build
    /// contains it is `available_backends` on the NAT observation.
    pub nat_backend: String,
    pub lease_path: String,
    /// Where this network namespace keeps the forwarding ownership record.
    ///
    /// Deliberately **not** a per-slice path: a `<lease_path>.forwarding` file is
    /// the pre-global shape this build refuses (`forwarding_legacy_baseline`),
    /// because `net.ipv4.ip_forward` is one sysctl for the namespace and two
    /// slices recording it separately cannot order their writes. The path is
    /// configuration, so it is displayed as configuration — naming it never
    /// claims the record exists, was readable, or is this slice's.
    pub forwarding_state_path: String,
    /// The source-validation policy **as configured**: `auto`, `rp_filter`, or
    /// `off` (the audit's `P0-A` gap stated rather than hidden). This is what was
    /// *asked for*; it does not answer what the gateway will attempt, because
    /// `auto` — the shipped default — resolves against the ingress list.
    pub source_validation: String,
    /// What [`LanPlanView::source_validation`] **resolves to** for this plan:
    /// `rp_filter` or `off`, never `auto`.
    ///
    /// Two words, two facts, and the plan needs both: `auto` alone cannot tell an
    /// operator whether a check will be attempted, and the resolved word alone
    /// hides that this gateway was never told to validate anything directly. The
    /// resolution is a pure function of the configuration (it never reads
    /// `/proc`), so it is configuration — whether the check is *in place* is
    /// `source_validation_strict` on the observation.
    pub source_validation_resolved: String,
    /// The configured ingress interfaces the policy applies to.
    ///
    /// Empty with `rp_filter` is the named gap
    /// `source_validation_unconfigured`, not a row to skip: a policy that is on
    /// and names nothing is refused at `apply`, and the plan states it before an
    /// operator tries to start.
    pub wan_interfaces: Vec<String>,
}

/// `GET /api/v1/lan/status`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanStatus {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub state: String,
    pub reason: String,
    pub plan: Option<LanPlanView>,
    pub nat: Option<NatStatus>,
    pub dhcp: DhcpCounters,
    pub dns: DnsCounters,
    pub leases: LeaseSummary,
    pub restored: u64,
}

/// `GET /api/v1/lan/config`: the plan projection plus whether the slice exists.
///
/// `enabled` is the authoritative answer to "is this slice configured". A
/// configured-but-stopped slice reports `已停用` + `lan_disabled` from the core
/// service (see `lan_api::LAN_STOPPED_REASON_NOTE`), so the state word alone
/// cannot distinguish "no LAN in the config" from "LAN configured, not started".
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanConfig {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub enabled: bool,
    pub state: String,
    pub plan: Option<LanPlanView>,
}

/// One lease as the privacy-reduced surface reports it: no raw MAC, no write
/// affordance, and `client` is documented as a lease key.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Lease {
    pub client: String,
    pub address: String,
    pub state: String,
    pub hostname: Option<String>,
    pub expires_at: u64,
    pub seconds_remaining: u64,
}

/// `GET /api/v1/lan/leases`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanLeases {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub enabled: bool,
    pub opened: bool,
    pub summary: LeaseSummary,
    pub leases: Vec<Lease>,
}

impl Contract for LanStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

impl Contract for LanConfig {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

impl Contract for LanLeases {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// The word this screen may show, and whether the gateway sent one it does not
/// own. A foreign value is named next to `未知` rather than translated.
pub fn lan_word(state: &str) -> (&'static str, bool) {
    match LAN_STATES.iter().find(|word| **word == state) {
        Some(word) => (word, false),
        None => (LAN_UNKNOWN, true),
    }
}

/// The shape class for a word. It is a *shape*; the word next to it carries the
/// meaning, so colour is never the only channel. Each lifecycle word has its own
/// shape, and a foreign word gets the unknown shape rather than a status colour
/// it has not earned.
pub fn state_shape(word: &str, foreign: bool) -> &'static str {
    if foreign {
        return "unknown";
    }
    match word {
        LAN_RUNNING => "running",
        LAN_STOPPED => "not-started",
        LAN_RECOVERY => "recovery",
        _ => "unknown",
    }
}

/// One lifecycle control: whether it may be pressed, why not, and its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub enabled: bool,
    pub reason: Option<&'static str>,
}

impl Control {
    /// Available, with nothing to explain.
    fn open() -> Self {
        Self::available(None)
    }

    /// Available, and carrying the caveat that its result can still be
    /// `需恢复`. Availability and the caveat are separate facts, so this is not
    /// `refused` with the flag flipped afterwards.
    fn available(reason: Option<&'static str>) -> Self {
        Self {
            enabled: true,
            reason,
        }
    }

    fn refused(reason: &'static str) -> Self {
        Self {
            enabled: false,
            reason: Some(reason),
        }
    }
}

/// Everything the lifecycle card is allowed to offer for one observation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanPolicy {
    pub word: &'static str,
    /// The gateway sent a state word outside the LAN lifecycle vocabulary.
    pub foreign: bool,
    /// The slice is not configured; there is no lifecycle to control at all.
    pub unconfigured: bool,
    pub start: Control,
    pub stop: Control,
    /// `需恢复`: a resource may still be owned, so a retry must not be offered.
    pub recovery: bool,
    pub recovery_note: Option<&'static str>,
    /// The last lifecycle call's outcome is unknown, so *every* lifecycle verb is
    /// refused until a status read answers. Distinct from `recovery`: a recovery
    /// slice has a known state and one safe release action, while this one has no
    /// trustworthy state at all — the call that would have produced one never
    /// answered.
    pub unknown: bool,
}

/// Why `start` is refused while the slice is unconfigured. The gateway answers
/// `POST /api/v1/lan/start` with `lan_disabled`; the control says so up front.
pub const UNCONFIGURED_START: &str =
    "配置中没有 [lan]，起点被拒（lan_disabled）；界面不提供伪造的启动入口";

/// Why `stop` is refused while the slice is unconfigured: there is nothing the
/// gateway could release.
pub const UNCONFIGURED_STOP: &str =
    "配置中没有 [lan]，没有可释放的资源（停用是当前状态，不是动作结果）";

/// Why a running slice refuses a second start: the gateway's own kind is
/// `already_started`, and a second NAT apply is explicitly not performed.
pub const ALREADY_RUNNING_START: &str =
    "已在运行中（网关以 already_started 拒绝第二次 start，且不会二次应用 NAT）";

/// The reason a `需恢复` slice offers no retry. It is a design constraint from
/// the v0.3.0 slice: a recovery slice may still own the nftables table, the
/// forwarding sysctl or the lease book, and pressing start again would ask the
/// operator to believe the retry itself is the fix.
pub const RECOVERY_START_REFUSED: &str =
    "状态为需恢复：可能仍持有 NAT 表 / 转发开关 / 租约账本，重试不是修复路径，故不提供 start";

/// `stop` stays available in `需恢复` because it releases what may still be
/// owned, and its own result can honestly remain `需恢复`.
pub const RECOVERY_STOP: &str =
    "可尝试释放：先解绑再撤销 NAT；结果仍可能是需恢复（lan_stop_incomplete）";

/// `stop` on a stopped slice would be a no-op dressed as an action. The gateway
/// answers `已停用` idempotently, but there is nothing for the operator to do.
pub const STOPPED_STOP_REFUSED: &str =
    "已停用：没有可释放的资源；网关的重复 stop 幂等返回已停用，不是动作结果";

/// What the view says when it cannot read the state word at all.
pub const UNREADABLE: &str =
    "后端返回的状态词不在本视图可读的词表内，按未知呈现；因此不提供生命周期操作";

/// The explanation shown next to a `需恢复` slice.
pub const RECOVERY_NOTE: &str = "需恢复表示某一步已失败且可能仍有资源被持有（NAT 表 / net.ipv4.ip_forward / 租约账本 / 端口绑定）。本视图不宣称这些资源已恢复，也不提供「重试即成功」的入口；请先读取 status 的具名 reason，必要时执行 stop 释放，再决定是否 start。";

/// Decides the lifecycle controls from the wire evidence only.
///
/// The order matters: an unconfigured slice has no lifecycle at all, an
/// unreadable word forbids every control, and `需恢复` forbids `start` before the
/// running/stopped cases are considered.
pub fn policy(enabled: bool, state: &str) -> LanPolicy {
    let (word, foreign) = lan_word(state);
    if !enabled {
        return LanPolicy {
            word,
            foreign,
            unconfigured: true,
            start: Control::refused(UNCONFIGURED_START),
            stop: Control::refused(UNCONFIGURED_STOP),
            recovery: false,
            recovery_note: None,
            unknown: false,
        };
    }
    if foreign {
        return LanPolicy {
            word,
            foreign,
            unconfigured: false,
            start: Control::refused(UNREADABLE),
            stop: Control::refused(UNREADABLE),
            recovery: false,
            recovery_note: None,
            unknown: false,
        };
    }
    match word {
        LAN_RECOVERY => LanPolicy {
            word,
            foreign,
            unconfigured: false,
            start: Control::refused(RECOVERY_START_REFUSED),
            stop: Control::available(Some(RECOVERY_STOP)),
            recovery: true,
            recovery_note: Some(RECOVERY_NOTE),
            unknown: false,
        },
        LAN_RUNNING => LanPolicy {
            word,
            foreign,
            unconfigured: false,
            start: Control::refused(ALREADY_RUNNING_START),
            stop: Control::open(),
            recovery: false,
            recovery_note: None,
            unknown: false,
        },
        _ => LanPolicy {
            word,
            foreign,
            unconfigured: false,
            start: Control::open(),
            stop: Control::refused(STOPPED_STOP_REFUSED),
            recovery: false,
            recovery_note: None,
            unknown: false,
        },
    }
}

/// The reason paragraph shown for a control the policy itself allows. It is the
/// promise the gateway's own order makes, not a guess about the outcome.
pub const START_AVAILABLE: &str =
    "可用：网关会先应用 NAT 再绑定端口；任一失败则回滚 NAT 并进入需恢复。";
pub const STOP_AVAILABLE: &str = "可用：先解绑端口，再撤销 NAT 并恢复 ip_forward。";

/// Why the `<1024` read-only band withholds every lifecycle verb. It is a
/// width fact, not a gateway fact, so it is named *in front of* a policy refusal
/// rather than instead of it: an operator reading the reason must be able to tell
/// "the gateway would not allow this" from "this viewport does not allow this".
pub const BELOW_BAND_REFUSED: &str =
    "当前视口为降级只读区（<1024）：此宽度不提供生命周期操作，故本控件不可用";

/// The `<1024` band's headline when the band withholds *every* control.
///
/// The claim is about what this width renders, not about the view as a whole: a
/// page that said "no lifecycle operation" while some other usable control was on
/// screen would be describing a different page.
pub const BELOW_BAND_HEADLINE: &str = "当前视口为降级只读区（<1024），本视图不提供生命周期操作";

/// The same headline under the unknown-outcome lock, and it is a different claim.
///
/// The lock's card renders one control that *is* usable at any width — the status
/// read, which is the only exit from an unanswered call — so "this view offers no
/// usable button" would contradict the one thing on screen the operator must press.
/// Naming the narrower fact (no *lifecycle* button is rendered) keeps the band
/// true and keeps the read from reading as something the width took away.
pub const BELOW_BAND_HEADLINE_LOCKED: &str =
    "当前视口为降级只读区（<1024），本视图不渲染生命周期按钮";

/// The band's detail when it withholds every *lifecycle* control.
///
/// The claim is narrower than "no usable button is rendered", because that
/// sentence was false: the toolbar's `重新查询` (`lan-refresh`) is rendered and
/// enabled at every width, and it is the read that keeps the observation fresh.
/// A band that denied its existence would also deny the operator the only
/// control the band's own CLI alternative is a substitute for. So the detail
/// names what the width actually takes away — the lifecycle verbs — and says
/// which control survives it.
pub const BELOW_BAND_DETAIL: &str = "此宽度下不渲染生命周期按钮；只读观测与刷新 status 仍可用。请在 1024 px 及以上视口操作，或使用本地替代路径——该命令由本状态的策略决定，不提供网关会拒绝的动词。";

/// The band's detail under the lock.
///
/// It names both halves the operator can see: the observation is read-only, and
/// the *only* control is still the status read. Without the second half the band
/// would read as "nothing is pressable here" while the card's exit is.
pub const BELOW_BAND_DETAIL_LOCKED: &str = "此宽度下只渲染只读观测与刷新 status 的唯一出口，不渲染生命周期按钮。请在 1024 px 及以上视口操作，或使用本地替代路径——该命令由本状态的策略决定，不提供网关会拒绝的动词。";

/// The band's headline, decided by whether an answer is still owed.
///
/// A pure function so the browser gate and the unit tests check the same rule
/// instead of the copy matching by accident: the band may only say "no usable
/// buttons" when it renders none, and under the lock it never does.
pub fn band_headline(locked: bool) -> &'static str {
    if locked {
        BELOW_BAND_HEADLINE_LOCKED
    } else {
        BELOW_BAND_HEADLINE
    }
}

/// The band's detail sentence, by the same rule as [`band_headline`].
pub fn band_detail(locked: bool) -> &'static str {
    if locked {
        BELOW_BAND_DETAIL_LOCKED
    } else {
        BELOW_BAND_DETAIL
    }
}

/// A refusal the policy cannot name would be a control disabled for no stated
/// reason, which is the failure this view exists to avoid.
pub const UNNAMED_REFUSAL: &str =
    "不可用：本视图没有该控件的具名原因；请以 GET /api/v1/lan/status 的 reason 为准";

/// The local CLI alternative offered when the band withholds the control.
///
/// Each one is a command `loimi` actually publishes (`lan start|stop|status`), and
/// `--config` is the global flag with the same default the UI documents. The band
/// must never name a verb the gateway would refuse: that would hand the operator
/// the "retry and it will work" path the design forbids in `需恢复`.
pub const LAN_CLI_START: &str = "loimi lan start --config loimi.toml";
pub const LAN_CLI_STOP: &str = "loimi lan stop --config loimi.toml";
pub const LAN_CLI_STATUS: &str = "loimi lan status --config loimi.toml";

/// A lifecycle control's visible label.
///
/// The word "不可用" belongs in the label, not only in the reason paragraph: a
/// disabled button whose name still reads "停止 LAN" is heard by a screen reader
/// as an offered action, and the `aria-describedby` sentence is announced only if
/// the user asks for it. The reason and the label therefore carry the same verdict.
pub fn control_label(name: &str, available: bool) -> String {
    if available {
        name.to_string()
    } else {
        format!("{name}（不可用）")
    }
}

/// The reason paragraph bound to a control by `aria-describedby`.
///
/// `available` may be false for two different reasons — the policy refuses it, or
/// this viewport withholds it — and both are stated. A control the policy allows
/// but the band withholds keeps the gateway's caveat (e.g. `stop` in `需恢复` can
/// still end in `需恢复`), so the release action is not dressed up as a fix. When
/// `below_band` is set the paragraph also names the local command that stands in
/// for this control, because the CLI alternative is part of the reason a withheld
/// control is not merely missing.
pub fn control_reason(
    control: &Control,
    available_note: &'static str,
    below_band: bool,
    alternative: &'static str,
) -> String {
    let base = match (below_band, control.enabled, control.reason) {
        (true, _, Some(caveat)) => format!("{BELOW_BAND_REFUSED}；网关侧说明：{caveat}。"),
        (true, _, None) => format!("{BELOW_BAND_REFUSED}。"),
        (false, true, Some(caveat)) => caveat.to_string(),
        (false, true, None) => available_note.to_string(),
        (false, false, Some(refusal)) => refusal.to_string(),
        (false, false, None) => UNNAMED_REFUSAL.to_string(),
    };
    if below_band {
        format!("{base}本地替代：{alternative}")
    } else {
        base
    }
}

/// The local CLI invocation that stands in for one control the band withholds.
///
/// A control the policy itself allows gets its own verb; a control the policy
/// refuses falls back to [`cli_alternative`], so the paragraph never proposes the
/// verb the gateway would reject (notably `start` in `需恢复`).
pub fn band_alternative(
    policy: &LanPolicy,
    control_enabled: bool,
    own: &'static str,
) -> &'static str {
    if control_enabled {
        own
    } else {
        cli_alternative(policy)
    }
}

/// The local CLI invocation that stands in for the control the band withholds.
///
/// It is derived from the same [`LanPolicy`] the buttons come from, so the band
/// cannot drift from the screen: `运行中` and `需恢复` hand the operator `stop`
/// (the only verb those states allow), `已停用` hands `start`, and a slice with no
/// lifecycle at all — unconfigured, or a state word this view cannot read —
/// hands `status`, because there is no verb the gateway would accept.
pub fn cli_alternative(policy: &LanPolicy) -> &'static str {
    // The unknown-outcome lock comes first: neither verb may be run again, so the
    // only legal local command is the read that resolves the state.
    if policy.unknown || policy.unconfigured || policy.foreign {
        return LAN_CLI_STATUS;
    }
    if policy.recovery || policy.word == LAN_RUNNING {
        return LAN_CLI_STOP;
    }
    if policy.start.enabled {
        return LAN_CLI_START;
    }
    LAN_CLI_STATUS
}

/// The stage a lifecycle call reports when the gateway cannot say what it did.
///
/// `crates/loimi/src/lan_api.rs` (and `api::ApiError::unknown_outcome`) publish
/// this word for `POST /api/v1/lan/start`/`stop` when the blocking work outlived
/// the request: the work was **not** cancelled, so it may still start or stop the
/// slice. It is deliberately not `lan_timeout` — a read that timed out can simply
/// be repeated, a mutation that timed out cannot.
pub const LAN_OUTCOME_UNKNOWN_STAGE: &str = "lan_outcome_unknown";

/// The only endpoint that can answer "what did that call do?".
///
/// Both `outcome_unknown` and `lifecycle_busy` name it, and it is the *only*
/// exit from the unknown state: pressing the verb again would ask the gateway to
/// decide the slice twice, and the second call is refused (`already_started` /
/// `lifecycle_busy`) with a word that no longer describes the first one.
pub const LAN_STATUS_PATH: &str = "/api/v1/lan/status";

/// A lifecycle call whose outcome this client cannot state.
///
/// Carried verbatim from the failure envelope: the `stage` names the seam that
/// could not answer and the `kind` says which of the two unresolved states it is
/// (`outcome_unknown` — the call outlived its deadline; `lifecycle_busy` — an
/// earlier call of the same gate still runs). No field is invented, and no
/// `outcome` word is used as the key: `api::ApiError` keys the verdict on `kind`
/// on purpose so a future seam cannot reclassify a known refusal as unresolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownOutcome {
    pub stage: String,
    pub kind: Option<String>,
    /// `(state, reason)` as it was on screen when the call was launched.
    ///
    /// It is the *baseline* the exit read is compared against. Without it the
    /// screen could not tell "the next observation is the call's result" from
    /// "the next observation is the one we already had", and it would have to
    /// either unlock on any read (claiming an outcome it did not see) or never
    /// unlock at all (a dead end).
    pub baseline: Option<(String, String)>,
    /// Which lifecycle verb this page sent (`start` / `stop`), when it knows.
    ///
    /// The gateway's envelope names the stage and the kind, not the verb, so this
    /// is *this client's* record of what it sent. It is evidence, not a verdict:
    /// it is shown next to the lock and persisted with it, so after a refresh the
    /// operator can still see which verb is unanswered. `None` means the record
    /// did not say — a restored record that predates this field, or a lock that
    /// arrived without a press of this page.
    pub verb: Option<String>,
    /// The action the gateway named in `details.operator_action`, verbatim.
    ///
    /// It is `Some("restart_process")` for both unresolved kinds and `None` when
    /// a record predates the field. Kept rather than assumed so the screen can
    /// repeat the gateway's own word — and can say "the envelope named no action"
    /// instead of inventing one — and so a stored record cannot smuggle in an
    /// action the gateway never published.
    pub operator_action: Option<String>,
    /// The gateway's explanation of that action, verbatim.
    ///
    /// The gateway distinguishes the two causes here (a call past its deadline vs
    /// a gate still held), and that difference is the whole reason the note is
    /// carried rather than re-worded by this page.
    pub operator_action_note: Option<String>,
}

/// What a status read proves about an unanswered lifecycle call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownResolution {
    /// The observation moved away from the baseline: the gateway is reporting a
    /// state the call did not have before it was sent, so the lock may be released.
    Moved,
    /// The observation is exactly the baseline. The call may still be running, so
    /// the state stays unknown and the screen says so instead of unlocking.
    Unchanged,
    /// No baseline was recorded (a restored session, or a call launched from a
    /// view that had no observation). Nothing can be concluded from a read.
    NoBaseline,
}

impl UnknownOutcome {
    /// The published path this state's only exit reads. It is a constant, not the
    /// value the envelope happened to name: a client does not follow a URL a
    /// response hands it, and the two are pinned to each other by a test.
    pub fn exit_path(&self) -> &'static str {
        LAN_STATUS_PATH
    }

    /// Records what the screen was showing when the call was sent.
    pub fn with_baseline(mut self, state: &str, reason: &str) -> Self {
        self.baseline = Some((state.to_string(), reason.to_string()));
        self
    }

    /// Whether the fresh observation resolves the unknown outcome.
    ///
    /// Only a *moved* observation counts. A read that returns the same
    /// `(state, reason)` is not evidence that the call finished: the worker was
    /// never cancelled and may still settle the slice a moment later. An equal
    /// pair is therefore the calm answer — keep the lock, say why — rather than
    /// an unlock nobody proved.
    pub fn resolution(&self, fresh_state: &str, fresh_reason: &str) -> UnknownResolution {
        match &self.baseline {
            Some((state, reason)) if state == fresh_state && *reason == fresh_reason => {
                UnknownResolution::Unchanged
            }
            Some(_) => UnknownResolution::Moved,
            None => UnknownResolution::NoBaseline,
        }
    }

    /// What the screen says. It names the state, states that nothing was retried,
    /// and names the one exit — never "try again".
    ///
    /// The exit has two halves and the sentence keeps them together: the status
    /// read is how the operator learns what happened, and — when the gateway said
    /// so — restarting the process is what ends a worker this slice cannot cancel.
    /// A sentence that named only the read would describe a loop, not an exit.
    pub fn sentence(&self) -> String {
        format!(
            "`{stage}`（kind={kind}）：网关无法回答这次生命周期调用做了什么——它没有被取消，\
可能仍在执行，也可能已经改变了切片。本视图不重试、不换动词、不宣称结果。\
唯一出口是重新读取 {path}：只有网关的下一次观察能说明切片现在是运行中、已停用还是需恢复。\
若该观察仍报告同一次调用未答复，网关公布的运维动作是 {action}（{label}）：{limit}",
            stage = self.stage,
            kind = self.kind.as_deref().unwrap_or("未提供"),
            path = self.exit_path(),
            action = self.operator_action.as_deref().unwrap_or("（信封未给出）"),
            label = self
                .operator_action_label()
                .unwrap_or("本页未收到该动作的具名值"),
            limit = UNKNOWN_SELF_HEAL_LIMIT,
        )
    }
}

/// Whether a lifecycle failure is an *unknown outcome* rather than a refusal.
///
/// Keyed on the envelope's `kind` (plus the stage as a fallback), exactly as the
/// CLI's `main::unresolved_lifecycle` does, so the client, the CLI and the
/// gateway cannot disagree about which failures may be retried: a known refusal
/// (`already_started`, `lan_disabled`) stays a refusal, and only the two verbs
/// that may still take effect are treated as unresolved. The HTTP code is not the
/// key — `unknown_outcome` answers 503 and `lifecycle_busy` answers 409, and both
/// are unresolved for the same reason.
pub fn unknown_outcome(failure: &ApiFailure) -> Option<UnknownOutcome> {
    let envelope = failure.envelope.as_deref()?;
    let kind = envelope.kind.as_deref();
    if !is_unresolved_kind(kind, &envelope.stage) {
        return None;
    }
    Some(UnknownOutcome {
        stage: envelope.stage.clone(),
        kind: kind.map(str::to_string),
        baseline: None,
        verb: None,
        // Read from the envelope, not assumed from the kind: a gateway that
        // named no action leaves the page saying so, and the *only* word this
        // client keeps is the one the gateway published.
        operator_action: envelope
            .details
            .as_ref()
            .and_then(|details| details.operator_action.clone()),
        operator_action_note: envelope
            .details
            .as_ref()
            .and_then(|details| details.operator_action_note.clone()),
    })
}

/// The one rule that decides whether a `(stage, kind)` pair may hold the lock.
///
/// It is shared by the wire decoder and the sessionStorage restorer so a tampered
/// record cannot become a lock the gateway would never have produced: a record
/// whose kind is a *known refusal* (`already_started`, `lan_disabled`) is dropped,
/// exactly like a failure envelope carrying it.
///
/// `kind` decides when it is present, and the stage is only a fallback for the
/// envelope that names the seam without naming the kind. The order is the point:
/// every unresolved envelope the gateway sends carries `stage=lan_outcome_unknown`,
/// so a stage-first rule would accept *any* kind written beside that stage — and a
/// record whose `kind` is `already_started` would restore as a lock for a call the
/// gateway already answered. `kind` is the verdict (`api::ApiError::verdict` and the
/// CLI's `unresolved_lifecycle` key on it alone); the stage only says where.
fn is_unresolved_kind(kind: Option<&str>, stage: &str) -> bool {
    match kind {
        Some(kind) => matches!(kind, "outcome_unknown" | "lifecycle_busy"),
        None => stage == LAN_OUTCOME_UNKNOWN_STAGE,
    }
}

/// What the screen says after the exit read did **not** resolve the outcome: the
/// observation came back identical, so the unanswered call may still be running.
///
/// Saying so, and keeping the lock, is the honest answer. Unlocking on any read
/// would claim an outcome the gateway never reported, and unlocking *after* a
/// retry would be the double decision the gateway's `lan_outcome_unknown` exists
/// to prevent.
pub const UNKNOWN_STILL_OPEN: &str = "已刷新 status，但观察到的状态与原因和调用前相同：那次调用可能仍在执行，结果依旧未知。锁保持；请再次刷新 status，不要重试生命周期动词。";

/// The same, when this client has no baseline to compare against — a restored
/// session never saw the state the call started from.
pub const UNKNOWN_NO_BASELINE: &str = "已刷新 status，但本页没有记录调用前的观察：一次读取不足以断定那次调用做了什么，结果依旧未知。锁保持；请核对租约、NAT 与 reason 后再决定，不要重试生命周期动词。";

/// The sentence for a read that *did* resolve the outcome.
pub const UNKNOWN_RESOLVED: &str =
    "刷新 status 得到新状态：这次生命周期调用的结果由该观察确定，锁解除。";

/// Applies one status observation to a recorded unknown outcome.
///
/// Returns `(resolved, sentence)`. It is the whole exit rule in one pure place:
/// the view renders the answer and the shell stores it, so neither can decide on
/// its own that a read was an answer.
pub fn after_status_read(
    unknown: &UnknownOutcome,
    fresh_state: &str,
    fresh_reason: &str,
) -> (bool, &'static str) {
    match unknown.resolution(fresh_state, fresh_reason) {
        UnknownResolution::Moved => (true, UNKNOWN_RESOLVED),
        UnknownResolution::Unchanged => (false, UNKNOWN_STILL_OPEN),
        UnknownResolution::NoBaseline => (false, UNKNOWN_NO_BASELINE),
    }
}

// ---------------------------------------------------------------------------
// Persisting the lock: schema, shape, and the one rule about a refresh
// ---------------------------------------------------------------------------

/// The sessionStorage slot the unknown-outcome lock is held in.
///
/// It is a third non-credential entry beside the credential and the write path's
/// unresolved idempotency key, and it holds no secret and no business data: it
/// says only that this tab sent a lifecycle verb whose outcome the gateway could
/// not state, and which verb that was. It is therefore never written to
/// `localStorage`, the URL, a log or an export. It is also deliberately *not*
/// cleared by logout: clearing it would hand an unanswered call a fresh set of
/// verbs, which is the retry the whole lock exists to prevent.
pub const LAN_UNKNOWN_SLOT: &str = "loimi.lan_unknown";

/// The record version written into that slot.
///
/// A record of anything but this version is refused rather than interpreted: the
/// shape may have changed, and guessing at an older one is exactly how a lock
/// becomes a claim nobody can audit. Refusing is safe in one direction only —
/// the page then says the lock could not be restored instead of unlocking quietly
/// (see [`LAN_LOCK_RECORD_REFUSED`]).
pub const LAN_UNKNOWN_RECORD_SCHEMA: u32 = 1;

/// The two lifecycle verbs a record may name.
pub const LAN_VERB_START: &str = "start";
pub const LAN_VERB_STOP: &str = "stop";

/// The one sentence that makes a refresh safe while the lock cannot be written.
///
/// It is the LAN counterpart of the write path's `LockUnpersisted` hazard, and it
/// exists for the same reason: a lock that lives only in memory dies with the
/// document, and the document is the only thing holding the verbs shut.
pub const LAN_LOCK_UNPERSISTED: &str =
    "本页的 LAN 未知态锁只存在于内存中：刷新会丢弃它，并使生命周期动词在那次调用仍未确认时重新可用";

/// What the page says when the stored record is present but unusable.
///
/// Dropping it is deliberate and it is named, not silent: the only record this
/// client can have written carries the schema, the two unresolved kinds and the
/// observation the verb was sent against, so an unusable one is not evidence of
/// anything this page can act on. The operator is told how to check the call by
/// hand — never invited to press a verb again.
pub const LAN_LOCK_RECORD_REFUSED: &str = "已丢弃 sessionStorage 中无法用于判定的未知态记录（schema、形状或调用前观察不合格）：本页不据此恢复锁。如那次生命周期调用仍待核对，请在本地执行 loimi lan status 核对，不要重试生命周期动词。";

/// The same record, when the store would not let the page delete it.
///
/// It differs from [`LAN_LOCK_RECORD_REFUSED`] in the one fact that matters: the
/// record is still there, so admitting it is not fully over — a later refresh meets
/// it again. Saying "已丢弃" here would be a false claim about the store.
pub const LAN_LOCK_RECORD_STUCK: &str = "sessionStorage 中的未知态记录无法用于判定，但本页也未能删除它：它在之后的刷新中会再次出现并被再次丢弃。请关闭该标签页以清除它；那次生命周期调用仍待核对时，请在本地执行 loimi lan status，不要重试生命周期动词。";

/// What the page says when a lock it is holding has no observation to compare
/// against and therefore cannot be persisted at all.
pub const LAN_LOCK_NO_BASELINE: &str = "本页记录不到这次调用前的观察，无法把该锁写入 sessionStorage：刷新会丢弃它。请在本页按 loimi lan status 核对，不要刷新，也不要重试生命周期动词。";

/// What the page says while a lifecycle verb is in flight and no lock exists yet.
///
/// The window is short and it is not empty: the request has been sent, the gateway
/// may already be applying NAT or binding the port, and the answer will arrive in
/// *this* document. A refresh here discards the only place the answer could land,
/// so the page asks before the document is replaced. It is a hazard of the same
/// kind as an unpersisted lock — the document is the only record — and it ends the
/// moment the call answers.
pub const LAN_CALL_IN_FLIGHT: &str = "一次生命周期调用正在进行，而它的答复只回到本页：刷新会丢掉该答复，使那次 start/stop 变成结果未知。请等它返回后再离开";

const STAGE_LIMIT: usize = 64;
const KIND_LIMIT: usize = 64;
const STATE_LIMIT: usize = 64;
const REASON_LIMIT: usize = 512;
/// The gateway's `operator_action_note` is one long sentence, not a field of
/// business data: the same bound as a `reason` keeps a stored record to the shape
/// this client writes without truncating the note the gateway actually sent.
const NOTE_LIMIT: usize = 512;

impl UnknownOutcome {
    /// Records which verb this page sent. Only the two published words are kept:
    /// anything else leaves the record's verb as it was, so a caller cannot write
    /// a verb the gateway never accepts into the evidence.
    pub fn with_verb(mut self, verb: &str) -> Self {
        if matches!(verb, LAN_VERB_START | LAN_VERB_STOP) {
            self.verb = Some(verb.to_string());
        }
        self
    }

    /// The recorded verb as the screen may show it, or nothing when the record
    /// does not say which verb is unanswered.
    pub fn verb_label(&self) -> Option<&'static str> {
        match self.verb.as_deref() {
            Some(LAN_VERB_START) => Some("启动 LAN（start）"),
            Some(LAN_VERB_STOP) => Some("停止 LAN（stop）"),
            _ => None,
        }
    }

    /// The operator action the screen may show: the gateway's word when it named
    /// the published one, nothing when the envelope named none.
    ///
    /// Anything else — a word this slice does not publish, or a stored record that
    /// claims one — yields `None`, so the screen says "no action was named" rather
    /// than rendering a suggestion the gateway never made.
    pub fn operator_action_label(&self) -> Option<&'static str> {
        match self.operator_action.as_deref() {
            Some(LAN_OPERATOR_ACTION) => Some(LAN_OPERATOR_ACTION_LABEL),
            _ => None,
        }
    }

    /// The gateway's note for that action, or nothing when the record or envelope
    /// carried none.
    pub fn operator_action_note(&self) -> Option<&str> {
        self.operator_action
            .as_deref()
            .filter(|action| *action == LAN_OPERATOR_ACTION)
            .and(self.operator_action_note.as_deref())
    }
}

/// The stored shape of a lock. Every field is optional in the *type* so a damaged
/// record decodes and is then refused by [`decode_unknown_record`] with a reason,
/// instead of failing at a place that cannot say why.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UnknownRecord {
    schema_version: u32,
    stage: String,
    kind: Option<String>,
    verb: Option<String>,
    baseline_state: Option<String>,
    baseline_reason: Option<String>,
    /// Optional because records written before this field existed are still
    /// readable: a lock restored from one keeps its hold and its exit read, and
    /// only loses the operator action — which the page then reports as "the
    /// record did not carry one" rather than filling in a word of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_action_note: Option<String>,
}

/// Whether a stored or recorded text field may be restored.
///
/// The limits are small on purpose: a value this long is not one this client
/// wrote, and a control character in a slot that is rendered back to the operator
/// is how a stored string becomes a line the page never intended to show.
fn bounded_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(|c| c.is_control())
}

/// The serialized lock, or nothing when this outcome cannot be restored.
///
/// `None` means the record would be refused by [`decode_unknown_record`] — the
/// caller must treat that as "this lock cannot be persisted" and say so, never as
/// "there is no lock". A record is only written when a refresh could *use* it, and
/// an outcome with no baseline can never be resolved by a read, so persisting one
/// would create a lock nobody can clear.
pub fn encode_unknown_record(unknown: &UnknownOutcome) -> Option<String> {
    let (state, reason) = unknown.baseline.as_ref()?;
    if !bounded_text(&unknown.stage, STAGE_LIMIT)
        || !unknown
            .kind
            .as_deref()
            .is_none_or(|kind| bounded_text(kind, KIND_LIMIT))
        || !unknown
            .verb
            .as_deref()
            .is_none_or(|verb| matches!(verb, LAN_VERB_START | LAN_VERB_STOP))
        || !unknown
            .operator_action
            .as_deref()
            .is_none_or(|action| action == LAN_OPERATOR_ACTION)
        || !unknown
            .operator_action_note
            .as_deref()
            .is_none_or(|note| bounded_text(note, NOTE_LIMIT))
        || !is_unresolved_kind(unknown.kind.as_deref(), &unknown.stage)
        || !bounded_text(state, STATE_LIMIT)
        || !bounded_text(reason, REASON_LIMIT)
    {
        return None;
    }
    serde_json::to_string(&UnknownRecord {
        schema_version: LAN_UNKNOWN_RECORD_SCHEMA,
        stage: unknown.stage.clone(),
        kind: unknown.kind.clone(),
        verb: unknown.verb.clone(),
        baseline_state: Some(state.clone()),
        baseline_reason: Some(reason.clone()),
        operator_action: unknown.operator_action.clone(),
        operator_action_note: unknown.operator_action_note.clone(),
    })
    .ok()
}

/// The lock a stored record restores, or nothing when it may not be restored.
///
/// Three things are checked, and each of them is what makes a restored lock worth
/// anything: the version (the shape is known), the kind and stage (this is a pair
/// the gateway could have named — a known refusal like `already_started` never
/// becomes a lock), and the baseline (the exit read needs something to compare
/// against, or the restored state would be the dead end
/// [`UNKNOWN_NO_BASELINE`] describes). A record that fails any of them is
/// dropped by the caller, which says so with [`LAN_LOCK_RECORD_REFUSED`].
pub fn decode_unknown_record(text: &str) -> Option<UnknownOutcome> {
    let record: UnknownRecord = serde_json::from_str(text).ok()?;
    if record.schema_version != LAN_UNKNOWN_RECORD_SCHEMA
        || !bounded_text(&record.stage, STAGE_LIMIT)
        || !record
            .kind
            .as_deref()
            .is_none_or(|kind| bounded_text(kind, KIND_LIMIT))
        || !is_unresolved_kind(record.kind.as_deref(), &record.stage)
        || !record
            .verb
            .as_deref()
            .is_none_or(|verb| matches!(verb, LAN_VERB_START | LAN_VERB_STOP))
        // An action this slice does not publish is refused rather than shown:
        // a stored record is not a source of operator actions, and rendering one
        // would put a word on screen that no gateway ever said.
        || !record
            .operator_action
            .as_deref()
            .is_none_or(|action| action == LAN_OPERATOR_ACTION)
        || !record
            .operator_action_note
            .as_deref()
            .is_none_or(|note| bounded_text(note, NOTE_LIMIT))
    {
        return None;
    }
    let (state, reason) = match (record.baseline_state, record.baseline_reason) {
        (Some(state), Some(reason))
            if bounded_text(&state, STATE_LIMIT) && bounded_text(&reason, REASON_LIMIT) =>
        {
            (state, reason)
        }
        // One half of the pair, or neither: there is no observation to compare a
        // read against, and this client never wrote such a record.
        _ => return None,
    };
    Some(UnknownOutcome {
        stage: record.stage,
        kind: record.kind,
        baseline: Some((state, reason)),
        verb: record.verb,
        operator_action: record.operator_action,
        operator_action_note: record.operator_action_note,
    })
}

/// Why this page cannot make its LAN lock survive a refresh, when it cannot.
///
/// Only a lock this page holds *without* the store holding it is a hazard: a
/// persisted lock comes back with the next document, so a refresh releases
/// nothing. Keeping the guard tied to that fact is what stops it from becoming a
/// routine obstacle to leaving the page, exactly like the write path's
/// `refresh_hazard`. The two causes need different answers from the operator: a
/// lock with no recorded observation can never be resolved by a read — the fix is
/// to check the call by hand — while a lock the store refused could still be
/// written if the tab had room. Naming both as "storage error" would hide that.
pub fn lan_call_hazard(in_flight: bool) -> Option<&'static str> {
    if in_flight {
        Some(LAN_CALL_IN_FLIGHT)
    } else {
        None
    }
}

/// Whether this page must ask before its document is replaced.
///
/// One guard serves both hazards because a document has one `onbeforeunload`: the
/// store hazard the write path already tracks, the LAN lock this page could not
/// persist, and a lifecycle verb whose answer is only coming back here. The order
/// is the order of the worse fact — a call nobody has recorded yet outranks a lock
/// that failed to persist, which outranks the write path's key — and it is a pure
/// function so the gate can check the precedence instead of the browser's mood.
pub fn unload_hazard(
    storage: Option<&'static str>,
    lock: Option<&'static str>,
    call: Option<&'static str>,
) -> Option<&'static str> {
    call.or(lock).or(storage)
}

pub fn lan_lock_hazard(unknown: &UnknownOutcome, persisted: bool) -> Option<&'static str> {
    if persisted {
        return None;
    }
    if unknown.baseline.is_none() {
        return Some(LAN_LOCK_NO_BASELINE);
    }
    Some(LAN_LOCK_UNPERSISTED)
}

/// Who renders the lock's single exit control on this render.
///
/// The card owns it while the card is on screen. The shell owns it otherwise —
/// another route, or a LAN view that cannot render the card because its status or
/// its configuration projection is not an observation. Two exits at once would be
/// two entries for one read, and the whole point of the state is that there is
/// exactly one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanExitOwner {
    Card,
    Shell,
}

/// Whether the shell must announce the LAN answer because the card cannot.
///
/// The card owns `#lan-action-status` on `/lan`; everywhere else that region is
/// not on screen, so an answer produced by the shell's own exit would be silence —
/// including the answer that resolved the lock, which must not disappear with the
/// notice it was reported in. While the lock is still held the shell's own notice
/// is the surface that carries it, so the answer stays inside that notice; once the
/// read resolved the lock the notice is gone, and this element is where the
/// sentence survives.
pub fn shell_announces_lan_answer(route: &str, locked: bool) -> bool {
    route != "/lan" && !locked
}

/// The same rule for an answer the shell notice reports *while* it holds the
/// lock: it belongs inside the notice, not beside it.
pub fn shell_notice_announces_answer(route: &str, locked: bool) -> bool {
    route != "/lan" && locked
}

pub fn exit_owner(route: &str, status_ready: bool, config_ready: bool) -> LanExitOwner {
    if route == "/lan" && status_ready && config_ready {
        LanExitOwner::Card
    } else {
        LanExitOwner::Shell
    }
}

/// Why every lifecycle control is unavailable while an outcome is unknown.
///
/// This is the design constraint, not a style choice: the retry that the UI must
/// not offer is the whole point of the gateway naming an unknown outcome instead
/// of a failure. A control that stayed pressable here would turn one unanswered
/// start into two.
pub const UNKNOWN_OUTCOME_LOCKED: &str = "不可用：上一次生命周期调用的结果未知（lan_outcome_unknown）。重试不是出口：先刷新 status 得到网关的观察";

/// The label of the single exit the unknown state offers.
pub const UNKNOWN_EXIT_LABEL: &str = "刷新 status（唯一出口）";

/// The operator action the gateway publishes for a wedged lifecycle worker.
///
/// Pinned to `crates/loimi/src/lan_api.rs`'s `LAN_OPERATOR_ACTION` by a test, and
/// never spelled out a second time in a view: one word for one exit.
pub const LAN_OPERATOR_ACTION: &str = "restart_process";

/// What the screen calls that action, in the operator's language.
///
/// It names the *process*, not the slice: restarting the slice (`start`/`stop`) is
/// the verb this state forbids, and a label that read "重启 LAN" would be that
/// verb wearing a different hat. The word the envelope carries stays next to it so
/// the screen and the wire can be compared by eye.
pub const LAN_OPERATOR_ACTION_LABEL: &str = "重启进程（restart_process）";

/// What the screen says when the gateway named no operator action at all.
///
/// Two envelopes can reach this page without the field: an older gateway, and a
/// lock restored from a record written before the field existed. Inventing
/// `restart_process` for them would be claiming an exit nobody published, so the
/// screen says so and keeps the read as the only exit it can prove.
pub const UNKNOWN_NO_OPERATOR_ACTION: &str =
    "网关的信封没有给出 operator_action：本页不代为指名运维动作，唯一出口仍是上面的 status 读取";

/// Why the page cannot carry out the action it shows.
///
/// It is a browser, not a supervisor: it has no handle on the gateway process, no
/// service manager and no privileged channel, so `restart_process` is *stated*, not
/// offered as a button. A control here would be a button that cannot work — and
/// the one thing worse than no exit is a pressable one that lies.
pub const UNKNOWN_RESTART_NOT_OFFERED: &str = "本页不能代为重启进程：它没有网关进程的句柄，也没有服务管理器通道。该动作由持有网关的部署方执行，本页只如实转述";

/// The boundary that makes the restart the *only* exit, stated where the operator
/// meets the lock.
///
/// Without it "restart the process" reads as advice among advice. With it the state
/// has one honest answer: the blocking worker cannot be cancelled from here, no
/// supervisor in this slice notices it and retries, and waiting on a status that
/// keeps reporting the same unanswered call is not progress.
pub const UNKNOWN_SELF_HEAL_LIMIT: &str = "本切片不能取消正在阻塞的生命周期工作线程，也没有任何自动重启/自愈机制会替你处理它：等待或重发 start/stop 都无法让这次调用结束。若读取 status 后仍看到同一次调用未答复，唯一剩余的出口是重启持有该工作线程的进程——这不是重试动词";

// ---------------------------------------------------------------------------
// The *record* refusals: a second family of `operator_action` words
// ---------------------------------------------------------------------------

/// The action that ends a cross-namespace refusal: point the record path at this
/// incarnation's own record.
///
/// Pinned to `loimi_core::lan::refusal::REPAIR_STATE_PATH` by a test — the page
/// does not own this vocabulary, core does. It is spelled here only so the view
/// can recognise the word and say what it means; a word it does not recognise is
/// shown verbatim with no gloss.
pub const REPAIR_STATE_PATH: &str = "repair_state_path";

/// The action that ends a no-namespace refusal: delete the record that names none.
pub const DELETE_STALE_RECORD: &str = "delete_stale_record";

/// The action that ends the pre-global refusal: delete the old baseline file.
pub const DELETE_LEGACY_BASELINE: &str = "delete_legacy_baseline";

/// The four namespace words, in the order the records raise them.
///
/// Pinned to `loimi_core::lan::NAMESPACE_KINDS` by a test, and the reason it is
/// duplicated rather than imported is the same one that makes the WASM crate
/// unable to depend on `loimi-core`: the browser bundle does not compile a
/// gateway. The duplication is therefore *checked* — every word here must be the
/// word core exports, and every word core exports must be here.
pub const NAMESPACE_KINDS: [&str; 4] = [
    "forwarding_foreign_namespace",
    "forwarding_state_no_namespace",
    "source_validation_foreign_namespace",
    "source_validation_state_no_namespace",
];

/// The fifth word of the record-refusal class: the pre-global baseline file.
///
/// It is the one row of `RECORD_REFUSALS` that is not a namespace word, and it is
/// its own action (`delete_legacy_baseline`) — the remedy is the old file, not the
/// record path.
pub const LEGACY_BASELINE_KIND: &str = "forwarding_legacy_baseline";

/// What the screen calls a record refusal's action, in the operator's language.
///
/// The wire word stays beside it so the screen and the envelope can be compared by
/// eye, exactly as [`LAN_OPERATOR_ACTION_LABEL`] does for the lifecycle exit. A
/// word this view does not know answers `None` and is printed verbatim — a
/// suggestion the gateway never made is worse than none.
pub fn record_operator_action_label(action: &str) -> Option<&'static str> {
    match action {
        REPAIR_STATE_PATH => Some("修记录路径（repair_state_path）"),
        DELETE_STALE_RECORD => Some("删除陈旧记录（delete_stale_record）"),
        DELETE_LEGACY_BASELINE => Some("删除旧式基线（delete_legacy_baseline）"),
        _ => None,
    }
}

/// Why a record refusal's action is *not* the lifecycle's process restart.
///
/// The two families are separated by what a restart would achieve: the lifecycle
/// action ends a wedged worker, while these five refusals survive a restart —
/// the stale file is still there, so the next `start` meets the same answer. Saying
/// that on the screen is the difference between an operator repairing a named file
/// and one restarting a healthy gateway in a loop.
pub const RECORD_ACTION_IS_NOT_A_RESTART: &str = "这类拒绝不是「重启进程」：记录可读、网关零写，重启不会移走那份陈旧文件，下一次 start 会撞上同一句拒绝";

/// What the page says when a record refusal named an action it does not know.
pub const UNKNOWN_RECORD_OPERATOR_ACTION: &str =
    "网关公布了本视图不认识的 operator_action：原样显示该词，不代为解释，也不给替代动作";

/// The `operator_action` family a failure envelope belongs to.
///
/// One envelope carries at most one action word, but the *page* has two surfaces
/// (the lifecycle lock and the failure notice) and each explains a different exit.
/// This is the rule that keeps them from borrowing each other's word: the
/// lifecycle exit is the *process* restart, the record refusals are file actions,
/// and an unknown word belongs to neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorActionFamily {
    /// `restart_process`: an uncancellable lifecycle worker.
    LifecycleRestart,
    /// `repair_state_path` / `delete_stale_record` / `delete_legacy_baseline`: a
    /// readable record in the way, with **zero writes**.
    RecordRefusal,
    /// A word this slice does not publish. Shown verbatim, explained by nobody.
    Unrecognised,
}

/// Which family `action` belongs to. Object identity, not a prefix rule: a
/// lookalike (`repair_state_path_typo`) is `Unrecognised`, exactly as core's
/// `refusal_facts` refuses to classify one.
pub fn operator_action_family(action: &str) -> OperatorActionFamily {
    if action == LAN_OPERATOR_ACTION {
        return OperatorActionFamily::LifecycleRestart;
    }
    if matches!(
        action,
        REPAIR_STATE_PATH | DELETE_STALE_RECORD | DELETE_LEGACY_BASELINE
    ) {
        return OperatorActionFamily::RecordRefusal;
    }
    OperatorActionFamily::Unrecognised
}

/// The record refusal a failure envelope names, if it names one.
///
/// Both halves are required: a record refusal is a `409` that carries
/// `details.operator_action` **and** `details.operator_action_note`. An envelope
/// with the action but no note is not this family (the note is what explains why a
/// retry cannot work), and an envelope with neither is simply a failure with no
/// named exit — the failure notice says so rather than filling one in.
///
/// A known record kind allows an unfamiliar action to be quoted, never guessed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordRefusal {
    /// The envelope's `stage`, verbatim: the seam that reported the refusal.
    pub stage: String,
    /// The envelope's `kind`, verbatim.
    pub kind: Option<String>,
    /// The action core's table declared for that kind, verbatim.
    pub operator_action: String,
    /// Core's explanation of that action, verbatim.
    pub operator_action_note: String,
}

impl RecordRefusal {
    /// The action as the screen may show it: a label for a word this slice
    /// publishes, the raw word for one it does not.
    pub fn action_label(&self) -> String {
        match record_operator_action_label(&self.operator_action) {
            Some(label) => label.to_string(),
            None => self.operator_action.clone(),
        }
    }

    /// Whether this refusal's action is one of the three the page can gloss.
    ///
    /// A `false` here is not a failure: it is the case where the page prints the
    /// gateway's word and says it has no explanation of it.
    pub fn action_is_known(&self) -> bool {
        record_operator_action_label(&self.operator_action).is_some()
    }

    /// The action as the screen must show it when it is one this slice does **not**
    /// publish: the raw word, never a translation.
    ///
    /// It exists so the notice can render one labelled row for either case without
    /// the caller deciding: a known word gets its label (and the raw word in the row
    /// beside it), and an unknown one is printed as-is with the honest fallback
    /// beneath. Both readings are the gateway's word; only the first is explained.
    pub fn action_row(&self) -> String {
        match record_operator_action_label(&self.operator_action) {
            Some(label) => format!("{label} / {}", self.operator_action),
            None => self.operator_action.clone(),
        }
    }

    /// The paragraph under the refusal: the gateway's own note, plus the boundary
    /// that separates it from the lifecycle's restart.
    pub fn sentence(&self) -> String {
        format!(
            "{note}（网关说明，原样转述）{boundary}",
            note = self.operator_action_note,
            boundary = RECORD_ACTION_IS_NOT_A_RESTART,
        )
    }
}

/// The record refusal `failure` names, or `None` when it names none.
///
/// Keyed on the envelope's `details`, not on the HTTP status: a `409` is also how
/// `lifecycle_busy` answers, and that one *is* an unresolved lifecycle call with a
/// process restart — the two families share a status code and must not share a
/// branch.
pub fn record_refusal(failure: &ApiFailure) -> Option<RecordRefusal> {
    let envelope = failure.envelope.as_deref()?;
    let details = envelope.details.as_ref()?;
    let action = details.operator_action.as_deref()?;
    record_refusal_family_label(envelope.kind.as_deref()?)?;
    if action.trim().is_empty()
        || operator_action_family(action) == OperatorActionFamily::LifecycleRestart
    {
        return None;
    }
    let note = details.operator_action_note.as_deref()?;
    if note.trim().is_empty() {
        return None;
    }
    Some(RecordRefusal {
        stage: envelope.stage.clone(),
        kind: envelope.kind.clone(),
        operator_action: action.to_string(),
        operator_action_note: note.to_string(),
    })
}

/// Whether `kind` is one of the four namespace words core exports.
///
/// Kept here rather than in the test module so the rule is part of the client's
/// published surface and cannot be re-spelled inside a test.
pub fn is_namespace_kind(kind: &str) -> bool {
    NAMESPACE_KINDS.contains(&kind)
}

/// Which of the two record-refusal kinds a wire `kind` is, for the notice's label.
///
/// Core's table is five rows: four *namespace identity* words (the record names
/// another incarnation, or names none — the remedy is a path or a deletion) and the
/// pre-global baseline (a form this build refuses outright). The two remedying
/// actions differ in *what* has to move, and the operator's first question is which
/// case this is, so the label answers it from the kind core classified.
/// `None` for a kind that is neither: the page then says nothing about a family it
/// cannot place, rather than guessing one from the word's shape.
pub fn record_refusal_family_label(kind: &str) -> Option<&'static str> {
    if is_namespace_kind(kind) {
        return Some("命名空间身份拒绝（四个已导出的命名空间词之一）");
    }
    if kind == LEGACY_BASELINE_KIND {
        return Some("旧式基线拒绝（旧裸 <lease_path>.forwarding，本构建不认领）");
    }
    None
}

/// [`LanPolicy`] with both controls refused, because the last call's outcome is
/// unknown.
///
/// Applied *after* the policy is derived, so the word and the reasons the gateway
/// sent survive: the operator still sees which slice state the last observation
/// reported, and the lock is stated on top of it rather than replacing it.
pub fn with_unknown_lock(policy: &LanPolicy, locked: bool) -> LanPolicy {
    if !locked {
        return policy.clone();
    }
    LanPolicy {
        start: Control::refused(UNKNOWN_OUTCOME_LOCKED),
        stop: Control::refused(UNKNOWN_OUTCOME_LOCKED),
        unknown: true,
        ..policy.clone()
    }
}

/// The wire reason kinds this view can explain, by prefix. Everything else is
/// displayed verbatim with no gloss: the gateway names more failures than one
/// client may know, and a made-up explanation is worse than none.
///
/// A prefix matches only the kind itself or a kind followed by `:`/` `, so a
/// longer name that merely starts with a known one (`nat_residual_locked`,
/// `forwarding_baseline_clear=…`) never inherits the shorter note.
const REASON_NOTES: [(&str, &str); 38] = [
    // `lan_disabled` is `LanService`'s *initial* reason, so it means "this slice is
    // not running" and nothing more: a configured-but-stopped slice reports it too
    // (`lan_api::LAN_STOPPED_REASON_NOTE`). The note must not claim the slice is
    // unconfigured; `GET /api/v1/lan/config`'s `enabled` is the only authority.
    (
        "lan_disabled",
        "本切片未运行：这是服务初始状态的原因，配置过但从未启动的切片也会这样报告；是否配置以 /api/v1/lan/config 的 enabled 为准",
    ),
    ("lan_stopped", "上一轮 stop 已完成：先解绑，再撤销 NAT"),
    (
        "lan_running",
        "运行中：租约账本已打开，NAT 与 ip_forward 由本网关持有",
    ),
    (
        "lan_starting",
        "正在启动：顺序是打开租约账本 → 应用 NAT → 绑定 67 与 DNS 端口",
    ),
    ("lan_stopping", "正在停止：先解绑，再撤销 NAT"),
    (
        "nat_drift",
        "NAT 漂移：服务仍是运行中，但回读到的表或转发开关已不符，因此报需恢复",
    ),
    (
        "nat_foreign_table",
        "ip loimi 表存在但没有本方链：判定为他人所有，零改动",
    ),
    // The default profile (`NoneNatBackend`, `crates/loimi-core/src/lan/backend.rs`)
    // has no nftables object, so its whole verdict is one `ip_forward` read plus
    // this instance's own `apply` claim. Those are *two* inputs and four words, and
    // each word is a different fact — a single note for all four would have to say
    // "forwarding is on/off and maybe ours", which is the conflation the words
    // exist to prevent. `owned` stays `false` in every one of them: `ip_forward` is
    // machine-global, so observing `1` never proves this process wrote it, and only
    // `apply` can say "this instance took it". None of the four may be read as
    // "masquerade is working": this backend rewrites nothing (§5.4).
    //
    // A forwarding sysctl that cannot be *read* is not one of these four at all —
    // it reports `forwarding_unreadable: …` with `需恢复` and no note here, because
    // the text after the colon is the read error's own kind and message, not a
    // fixed vocabulary this view may paraphrase.
    (
        "nat_forwarding_owned",
        "默认档（none：只转发、不改写地址）的运行中形状：本实例确实 apply 过，且这次回读 net.ipv4.ip_forward 是 1。owned 仍为 false——ip_forward 是机器全局状态，读到 1 不证明是本进程写的，只有本实例的 apply 声明能说明「我接管了它」。这一支不证明有 masquerade 规则（本档不写任何表），也不证明本片不欠还原：是否还有转发基线待还，由状态词的 reason（nat_residual: forwarding_restore_pending）回答，不由这个 1 回答",
    ),
    (
        "nat_forwarding_drift",
        "转发漂移，因此报需恢复：本实例 apply 过，而这次回读的 net.ipv4.ip_forward 已不是 1（含 0 与其它值）。成功的 apply 只在确认开关为 1 之后才宣称接管，所以这个形状是一次成功的 apply 不该留下的；至于开关为何变回去（别的工具改的、还是某次还原只做了一半），这条观测不回答，界面也不替它回答。需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功",
    ),
    (
        "nat_forwarding_enabled_elsewhere",
        "转发开着，但不归本实例：本实例没有 apply 过，回读的 net.ipv4.ip_forward 却是 1。这个 1 可能是别的工具或先前进程打开的，本网关不能据此宣称拥有任何东西；它还原转发只按命名空间化身的那条转发记录（lan.forwarding_state_path，默认按命名空间化身派生为 /run/loimi/forwarding-<inode>-<cookie>.toml）写回，记录不指向本切片就一个字节也不写，所以不会替你把这个 1 关掉。已停用说的是本切片没有东西被本实例持有，不是这台机器的转发关着",
    ),
    (
        "nat_forwarding_disabled",
        "已停用且本实例无债：本实例没有 apply 过，回读的 net.ipv4.ip_forward 也不是 1。开关是关的，故没有需要回写的原值；这是默认档最常见的一支，是干净状态而不是故障。它也不证明本切片没欠别的账——若命名空间的转发记录仍指向本切片（lan.forwarding_state_path 有本片 owner 与未还的原值），本片仍会以 nat_residual: forwarding_restore_pending 报需恢复，那一条由状态词的 reason 说明",
    ),
    (
        "bind_failed_after_nat_rollback",
        "端口绑定失败，NAT 已回滚：没有留下 masquerade 规则",
    ),
    (
        "bind_failed_and_nat_cleanup_failed",
        "端口绑定失败，且 NAT 清理也失败：可能仍有规则与转发开关被持有，需人工核查",
    ),
    (
        "lan_stop_incomplete",
        "停止未完成：解绑或 NAT 撤销失败，因此不是已停用",
    ),
    (
        "lan_pool_exhausted",
        "地址池耗尽：运行中但无法再分配租约，因此上层聚合为降级",
    ),
    (
        "lan_status_unavailable",
        "状态不可观测：本视图显示未知，而不是沿用上一次的结论",
    ),
    // `LanService::status` (and `stop_stopped`): a `Stopped` slice that still
    // owes something reports `需恢复` with this reason, not `已停用`. The kind
    // covers **two** observations, and they are not the same fact:
    //
    // * an unclean NAT read — an owned `ip loimi` table (commonly a predecessor
    //   that died between `apply` and `remove`), a table without our chain, a
    //   table whose `ip_forward` is not `1`, or a readback of either that failed,
    //   so ownership cannot be settled. A table without our chain is *someone
    //   else's* (`nat_foreign_table_present`), which is why the note may not call
    //   every table in this branch ours;
    // * a durable forward baseline this slice still owes a restore for
    //   (`forwarding_restore_pending`) — the table may already be **gone** while
    //   the namespace record still holds the pre-enable value, so the gateway has
    //   not restored `ip_forward` from it or cleared the record. An unreadable
    //   record, or one whose content is not `0`/`1`, is that same debt. The pending
    //   answer is the record's, not the sysctl's: a clean sysctl beside a live
    //   record means no restore was proven, not that none is owed;
    // * a durable **reverse-path** record this slice still owes a restore for
    //   (`source_validation_pending`) — `rp_filter` is a second namespace-global
    //   resource with its own record, and it can be owed while `ip_forward` was
    //   already put back (or the reverse). It stays its own word because folding it
    //   into `forwarding_restore_pending` would name the wrong sysctl.
    //
    // A note that named only the owned table would tell the operator "our table is
    // still there" about the one shape where a table read sees nothing, so all three
    // sources are named here. More than one can hold at once; then the reason after
    // the colon is whichever `status` quotes first — the table/readback observation,
    // else forwarding, else the reverse-path record — so the colon is never
    // ambiguous about which branch answered. The suffix `last=` keeps the reason
    // stored before this observation (it may name a fact this read cannot see), so
    // the note must not claim the suffix belongs to the observation, and no reason
    // may replace another.
    (
        "nat_residual",
        "停止后仍有残留：服务已停，但这次观测不能证明本网关已把东西还清，故报需恢复而非已停用。冒号后的具名原因说明是哪一种来源，共三种，且三者是三笔不同的债：一是表读不干净——仍是本方的 ip loimi 表（nat_owned_table_present，多为此前进程 apply 后未撤销），或该次 NAT 观测本身就是需恢复（表无本方链时属他人所有，不能当自己的删；表在而 ip_forward 不是 1；表或转发开关读不出来）；二是只剩转发基线待还——forwarding_restore_pending：表可能已经不在，而命名空间化身的转发记录（lan.forwarding_state_path，默认按命名空间化身派生为 /run/loimi/forwarding-<inode>-<cookie>.toml，每命名空间化身一份）仍记着本切片的 owner 与启用转发前的原值，说明尚未还原并删除（读不出或不是 0/1 也算待还），判定依据是这条记录而非 ip_forward 当前读数，所以转发开关看着干净也不等于已还；三是反向路径记录待还——source_validation_pending：rp_filter 的每命名空间化身记录仍指向本切片，说明本网关写过的 strict 反向路径过滤还没还回去，此时补的是 rp_filter 而不是 ip_forward，把这一笔并进转发那笔会对操作员报错一个 sysctl，忽略它则会让已停用盖住一个本网关仍旧 strict 的命名空间。三者可能同时成立，此时冒号后按上列顺序引最靠前的那一路，其余由 last= 与前一次观测各自说明。last= 是先前存下的旧原因，可能描述本轮看不到的事实，原样显示且不声称属于本轮观测；需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试能成功",
    ),
    // `LanService::stop_stopped`: residue exists and the cross-process lease lock
    // cannot be taken, so this process cannot prove the table is its own. No
    // socket, no `nft` mutation and no sysctl write happens on that path.
    (
        "nat_residual_locked",
        "残留归属无法证明：本进程取不到该切片的租约锁，因此这张残留表不能当自己的删除，停止被拒绝且零改动（没有 nft 删除、没有 ip_forward 写入）；冒号后是网关给出的具名锁原因，持有方结束后再停止才是释放",
    ),
    // The ownership record the forwarding module keeps: **one per network
    // namespace incarnation** (`lan.forwarding_state_path`, default
    // `/run/loimi/forwarding-<inode>-<cookie>.toml`), carrying
    // `schema_version`/`netns_id`/`boot_id`/`netns_cookie`/`owner`/`baseline`/
    // `applied`. The default *name* carries both numbers on purpose: nsfs inode
    // numbers are handed back when a namespace dies, so an inode-only default put
    // a dead incarnation's record exactly where the live one's default pointed
    // (the measured B8 adoption). These kinds are the record's own vocabulary, and
    // they are not the table's: a slice can own no nftables object at all (`none`)
    // and still meet every one of them.
    //
    // `forwarding_foreign` is the collision the record exists to expose, so the
    // note may not offer to adopt, overwrite or restore anything: the pre-state it
    // names is another slice's, and a second slice that "took it over" would
    // restore a value nobody observed for it.
    (
        "forwarding_foreign",
        "转发记录属于别的切片：命名空间里那条记录（lan.forwarding_state_path，默认按命名空间化身派生为 /run/loimi/forwarding-<inode>-<cookie>.toml）写的 owner 不是本切片，因此本切片零 sysctl 写地拒绝，绝不接管、绝不覆盖、也不还原别人的原值。原因文本里列出记录路径、持有者的 lease 摘要与它记下的 baseline。要恢复转发请找到持有者由它停止，或由操作员确认无人使用后删除该记录，再让本切片重新记录原值——本视图不替你做这一步",
    ),
    // **Another namespace incarnation** (another namespace, another boot, or the
    // same reused nsfs inode in one boot), which is a different fact from another
    // slice in this one — and a different remedy: a sibling slice is stopped,
    // whereas a record that names another incarnation can never describe this one's
    // `ip_forward`, so only the *path* (or a stale file) can be fixed. `/run` is not
    // namespaced; the resource is. Nothing in it is this slice's to restore, and
    // nothing in it is this slice's to delete: it is the only evidence of that
    // incarnation's pre-state.
    //
    // The identity is the triple `(netns_id, boot_id, netns_cookie)`, compared in
    // that order because each dimension is reused at its own scale: an inode is
    // reused across boots, and nsfs hands the same inode out again *inside* one boot
    // (the measured B8 table). The cookie is `SO_NETNS_COOKIE`, drawn once per
    // namespace and never reused for the life of the boot — the only dimension that
    // separates two incarnations of one inode, which is why the default record
    // *name* carries it too and why a v2 record (namespace but no cookie) is
    // refused rather than adopted.
    (
        "forwarding_foreign_namespace",
        "转发记录写在另一个网络命名空间（或另一次启动，或同一次启动里复用同一 inode 的另一次化身）里：那条记录（lan.forwarding_state_path，默认按命名空间化身派生为 /run/loimi/forwarding-<inode>-<cookie>.toml，每命名空间化身一份，记录自带 netns_id/boot_id/netns_cookie）写的命名空间化身不是本网关所在的命名空间化身。网络命名空间隔离的是网络栈，`/run` 并不隔离，所以两条记录可以撞在同一个路径上——这正是记录要带命名空间身份的原因。身份是三元组，比较顺序是 inode → boot → cookie：inode 跨启动会复用，而同一次启动内 nsfs 的 inode 号也会被内核收回再发出去（实测同一个 inode 出现过两次、cookie 不同），只有 cookie（SO_NETNS_COOKIE，命名空间建立时分配一次、本次启动内不再复用）能区分两次化身。本切片因此零 sysctl 写、不还原任何原值，也绝不接管或删除那份记录：它是那个命名空间化身唯一的原值证据。它与 forwarding_foreign 是两件事：那一个是同一命名空间里的另一个切片，可让持有者停止；这一个是记录指错了命名空间化身，只能改路径。原因文本里依次是记录路径、写入时的命名空间化身（net:[inode] boot <uuid> cookie <cookie>）、持有者的 lease 摘要与它记下的 baseline。下一步只有两条：把 lan.forwarding_state_path 指到本命名空间化身自己的记录（默认路径本来就按命名空间化身派生），或确认无人使用后删除那份陈旧文件、让下一次 start 重新记录原值。本视图不替你做这一步。这一支报需恢复而不是已停用，是因为「已停用」会替一个本网关读不懂原值的命名空间作答；需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功",
    ),
    // A pre-global `<lease_path>.forwarding` names no slice and no namespace-wide
    // owner, so adopting it would let one slice restore a value recorded by
    // another. It is refused by name with zero writes, and the content is still
    // readable evidence an operator may inspect before deleting it.
    (
        "forwarding_legacy_baseline",
        "旧式裸转发基线 （租约路径追加 .forwarding） 存在：它是命名空间全局记录之前的按切片写法，无名无主，无法证明那条原值属于本切片，故按名拒绝且零 sysctl 写。记录本身仍是可读证据：先检查内容，再删除它，让下一次 start 重新记录原值——本视图不静默认领它",
    ),
    // An unreadable record is a debt, not an absence: "cannot read" never means
    // "there is nothing recorded", and guessing 0 would disable forwarding some
    // other tool enabled.
    (
        "forwarding_state_unreadable",
        "转发记录读不出来（或内容不可用）：缺 owner、owner 摘要格式不符、schema_version 不符、文件不可读都算这一类，因此按需恢复报，而不是已停用。冒号后是网关给出的具名 kind 与消息；本视图不猜原值、不覆盖记录，也不把「读不出」当成「没有记录」",
    ),
    // The record exists and parses, but carries **no** namespace identity: a
    // pre-B7 v1 file that predates the fields, a B7 v2 file that names the
    // namespace but not its incarnation, or a hand-written one. This is not the
    // unreadable case and not the foreign-incarnation case: nothing in it names an
    // incarnation, so *no* incarnation can claim it — including the one it happens
    // to sit in. Refused by its own name, and the next step is the upgrade the
    // record cannot do itself: read it (it is the only evidence of the pre-state),
    // delete it, correct the sysctl if needed, and start again so the next start
    // records a fresh pre-state.
    (
        "forwarding_state_no_namespace",
        "转发记录不带网络命名空间化身身份：记录存在也能解析，但 netns_id、boot_id 或 netns_cookie 缺失、为空或形状不对（也就是 B8 之前的形状：v1 连命名空间字段都没有，v2 带 inode 与 boot 却没有 cookie）。这一支既不是「读不出来」，也不是「属于别人」：一条不带命名空间化身的记录没有任何命名空间能证明它是自己的——包括它所在的那个——所以本切片零 sysctl 写地拒绝，不去认领、不覆盖、也不猜它的原值。记录是每命名空间化身一份（lan.forwarding_state_path 默认按命名空间化身派生为 /run/loimi/forwarding-<inode>-<cookie>.toml），身份是 netns_id、boot_id、netns_cookie 三元组：inode 号跨启动会复用，同一次启动内也会被回收再发，只有再配上 cookie 才能唯一。冒号后是网关给出的具名 kind 与消息，通常含它读到的 netns_cookie 原值。另一条相邻的拒绝属于另一个词：文件若还显式写着旧 schema_version（当前记录是 3），网关先按版本不符拒绝，那一条走 forwarding_state_unreadable——它的消息同样给出升级步骤。这一支报需恢复而不是已停用：没有记录能让本网关证明自己没欠东西。需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功。操作员该做的一步是升级：先读这份文件（它是上一版观测到的原值的唯一证据）、再删除它、必要时先把 net.ipv4.ip_forward 改回应有的值、最后重新 start；让下一次 start 观测当前 ip_forward 并记录原值——本视图不替你做，也不把它读成已还原",
    ),
    // The sysctl itself could not be read at all. This is the one forwarding kind
    // whose text after the colon is a read error, not a fixed vocabulary.
    (
        "forwarding_unreadable",
        "net.ipv4.ip_forward 读不出来：这次观测对转发开关一无所知，所以报需恢复而不是已停用，也不假设开关是关的。冒号后是读失败的具名 kind 与消息",
    ),
    // The record's own write path. A failed reserve/restore leaves the record and
    // the sysctl disagreeing, which is exactly the debt `nat_residual:
    // forwarding_restore_pending` later reports.
    (
        "forwarding_write",
        "转发记录或 ip_forward 写入失败：基线记录与开关可能已经不一致，因此不宣称接管成功、也不宣称已还原。冒号后是失败的具名 reason；下一次 start 会重新读出记录并拒绝绕过",
    ),
    (
        "forwarding_readback",
        "转发回读不符：写完 ip_forward 后读回的值不是刚写入的值，说明本次改动没有落地，按失败处理（不重试、不谎报成功）",
    ),
    // The refusal the sysctl seam produces when the file itself cannot be used.
    (
        "forwarding_unavailable",
        "转发开关不可用：/proc/sys/net/ipv4/ip_forward 不可读或不可写，通常是内核没有 ipv4 转发支持、或该文件在本命名空间里不存在。这是环境事实，重试不会改变它",
    ),
    // The third namespace half: source-address validation for forwarded traffic.
    // `rp_filter` is the audit's `P0-A` answer, and these five words are its own
    // vocabulary. Three of them (`FOREIGN`/`UNCONFIGURED`/`UNKNOWN_INTERFACE`) are
    // *refusals* — like `forwarding_foreign`, they fail the start before any sysctl
    // write — while `strict`/`drift`/`override`/`unreadable` are the four verdicts
    // an observation can carry. None of them may read as protection: only the
    // `strict` verdict is a claim that something is in place, and even that one is
    // a *readback*, not an intention.
    (
        "source_validation_strict",
        "反向路径校验已生效：本切片把 wan_interface 命名的 WAN 入口写成 rp_filter=1，且此刻每个接口的生效值（内核取 max(conf.<接口>, conf.all)）都是 strict。被丢弃的包不会出现在任何计数器里——实测 strict 丢弃只让 InReceives +1，InAddrErrors/InDiscards 与接口 drop 全为 0——所以证据只能是回读的生效 sysctl 值，不是计数。两个方向不在本机制内：LAN 入口按设计留 loose（被路由的 LAN 客户端反向路径本就不对称，写 strict 会丢合法客户端），因此 LAN 主机伪造 WAN 源地址的包仍会被转发，那属于 eBPF 数据面的源前缀检查",
    ),
    // All six of this module's reason kinds are `source_validation_<kind>:` shaped,
    // and `off` is no exception: `source_validation_off` is the kind core emits, so
    // a view reading it needs no special case for "the policy word is the kind".
    //
    // `off` is **not** the shipped default any more: the default is `auto`, which
    // resolves to `off` when no `wan_interface` is named. Both arrive as this one
    // kind, and both mean the same thing — nothing is validated and the gateway
    // said so — so one note covers them, and it says which configuration produced
    // it rather than claiming to be the only default.
    (
        "source_validation_off",
        "配置（或 auto 未解析出可用 ingress）为 off：本网关不校验转发流量的源地址，这是公开标准审计 v2 的 P0-A 缺口被明示接受的状态。它是「选定了不开启」，不是「没有数据」，也不是故障；本视图因此照常报 strict=false 与这个具名原因，不隐藏该行、不把它读成受保护",
    ),
    (
        "source_validation_override",
        "反向路径校验被命名空间级设置压过：conf.all.rp_filter 是 2（loose），而内核的生效值是 max(接口值, conf.all)，所以无论接口写成什么，生效值都是 loose。start 因此在写任何接口之前被拒绝——只写接口再报成功，就是报告一个自己没有的保护。本模块不写 conf.all：它与本切片不拥有的接口（隧道、容器桥）共享，而 2 常是运维为不对称路由特意设的值。冒号后是网关给出的 conf.all 读数；唯一的生产动作是把 conf.all 降到 0 或 1（由运维决定，本页不代为执行）",
    ),
    (
        "source_validation_drift",
        "反向路径校验漂移：本切片 apply 过，而这次回读的接口生效值已不是 strict（例如有人把 rp_filter 改回 0/2，或 conf.all 被改成 2）。成功的 apply 只会在回读确认 strict 之后宣称生效，所以这个形状是一次成功的 apply 不该留下的；需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功。冒号后是网关的具名读数与实际值",
    ),
    (
        "source_validation_unconfigured",
        "策略开着却没有可写的接口：lan.source_validation = rp_filter，而 lan.wan_interface 没有命名任何能被写成 strict 的入口（LAN 入口与 lo 按设计永不写）。配置阶段不能拒绝它（off 的切片合法地什么都不写），所以拒绝落在 apply：这样的网关会转发伪造源、却读起来像「已配置校验」，是最危险的失败方向。这是具名缺口，不是静默 no-op",
    ),
    (
        "source_validation_unreadable",
        "反向路径 sysctl 读不出来：既有 conf.all 也有 conf.<接口> 的读失败，都报需恢复而不是已停用，因为「读不出」不等于「没有保护生效」，也不等于「有效」。冒号后是读失败的具名 kind 与消息；本视图不猜值，也不把读失败当成 off",
    ),
    (
        "source_validation_foreign",
        "反向路径记录属于别的切片：命名空间里那份 rp_filter 记录（与转发记录同目录的 source-validation.toml，每命名空间化身一份）写的 owner 不是本切片，因此本切片零 sysctl 写地拒绝——绝不接管、绝不覆盖、绝不还原别人的原值。它与转发记录同源：能打开转发的切片才能收紧反向路径，所以两个 grant 是一个决定而非两个",
    ),
    // The reverse-path half's own namespace refusal. Same root cause as the
    // forwarding record's (`/run` is not namespaced, the `rp_filter` vector is),
    // and its own remedy: the per-interface baselines in it belong to interfaces of
    // the namespace they were observed in, so this slice may neither restore nor
    // delete them.
    (
        "source_validation_foreign_namespace",
        "反向路径记录写在另一个网络命名空间（或另一次启动，或同一次启动里复用同一 inode 的另一次化身）里：那份 rp_filter 记录（与转发记录同目录的 source-validation.toml，默认按命名空间化身派生为 /run/loimi/source-validation-<inode>-<cookie>.toml，每命名空间化身一份，记录自带 netns_id/boot_id/netns_cookie）写的命名空间化身不是本网关所在的命名空间化身。按接口记下的 rp_filter 原值属于「观测它们时那个命名空间化身的接口」，本网关在这里既不该还原、也不能删除它们：那份记录是那个命名空间化身唯一的原值证据。因此本切片零 sysctl 写、零还原地拒绝，绝不接管。它与 source_validation_foreign 是两件事：那一个是同一命名空间里的另一个切片，可让持有者停止；这一个是记录指错了命名空间化身，只能改路径。原因文本里依次是记录路径、写入时的命名空间化身（net:[inode] boot <uuid> cookie <cookie>）、持有者的 lease 摘要与它记下的策略与基线。下一步只有两条：把记录路径指到本命名空间化身自己的那份——反向路径记录的路径由 lan.forwarding_state_path 派生（同目录的 source-validation.toml；不配置时按命名空间化身派生）——或确认无人使用后删除那份陈旧文件、让下一次 start 重新观测并记录原值。本视图不替你做这一步。报需恢复而不是已停用，是因为「已停用」不能替一个本网关读不懂原值的命名空间作答；需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功",
    ),
    // The reverse-path record that names **no** namespace incarnation at all: a
    // pre-B7 (v1) or B7 (v2) file. Same answer as the forwarding side, for the
    // interfaces it names — no incarnation can prove the baselines are its own, so
    // none may restore them.
    (
        "source_validation_state_no_namespace",
        "反向路径记录不带网络命名空间化身身份：记录存在也能解析，但 netns_id、boot_id 或 netns_cookie 缺失、为空或形状不对（也就是 B8 之前的形状：v1 连命名空间字段都没有，v2 带 inode 与 boot 却没有 cookie）。一条不带命名空间化身的记录没有哪个命名空间能证明自己是它的主人——包括它所在的那个——所以本切片零 sysctl 写地拒绝，不认领这些接口基线、不还原、也不覆盖记录。记录是每命名空间化身一份，身份是 netns_id、boot_id、netns_cookie 三元组：inode 号跨启动会复用，同一次启动内也会被回收再发，只有再配上 cookie 才能唯一。冒号后是网关给出的具名 kind 与消息，通常含它读到的 netns_cookie 原值；若文件还显式写着旧 schema_version（当前是 3），网关会先按版本不符拒绝，那一条走 source_validation_unreadable——它的消息同样给出升级步骤。这一支报需恢复而不是已停用：没有记录能让本网关证明自己没欠东西。需恢复只说明还欠一次释放或还原，不代表已恢复，也不代表重试即成功。操作员该做的一步是升级：先读这份文件（那些按接口基线是上一版观测到的唯一证据）、再删除它、必要时先把 conf.<接口>.rp_filter 改回应有的值、最后重新 start；让下一次 start 重新观测 conf.<接口>.rp_filter 并记录新基线——本视图不替你做，也不把它读成已还原",
    ),
    (
        "source_validation_unknown_interface",
        "配置里的 wan_interface 在本命名空间不存在：没有该接口就没有可写的 sysctl，按具名失败处理，而不是跳过它把剩下的写完——跳过会让操作员以为整个列表都被校验了",
    ),
    (
        "source_validation_readback",
        "反向路径回读不符：写完 rp_filter 后读回的生效值不是 strict（可能是 masked /proc、容器里只读的 sysctl，写入被内核静默忽略），按失败处理，不重试、不谎报成功。还原同样回读自己的每一次写回，不完全时保留记录",
    ),
    // The old per-slice `forwarding_baseline` kind is deliberately **gone**: the
    // durable pre-state moved into the namespace record, and its failures are the
    // six `forwarding_*` kinds above. A note for a kind no gateway emits any more
    // would be an invented cause — the operator would look for a wire word the
    // gateway stopped producing.
];

/// A plain-language explanation of a wire reason kind, or `None` when the UI has
/// none. `None` is the honest answer: the raw reason is still displayed.
pub fn reason_note(reason: &str) -> Option<&'static str> {
    if reason.is_empty() {
        return None;
    }
    REASON_NOTES
        .iter()
        .find(|(prefix, _)| kind_boundary(reason, prefix))
        .map(|(_, note)| *note)
}

/// The note for a kind **named inside** another reason's message.
///
/// The two namespace-refusal words do not always arrive as a top-level kind. A
/// record that names no namespace is a codec-level failure, so core raises it
/// through `forwarding_state` / `source_validation_state` and the wire text nests
/// the specific word inside that message:
///
/// ```text
/// forwarding_state_unreadable: forwarding_state: <path>: forwarding_state_no_namespace: the record …
/// nat_residual: forwarding_state_unreadable: forwarding_state: <path>: forwarding_state_no_namespace: …
/// ```
///
/// Without this lookup the operator would be told "the record could not be read"
/// for the one case whose next step is exact (delete the file, let the next start
/// record a fresh pre-state), and the word that says so would sit unread in the
/// raw text. So the card explains the deepest kind it can see named at a kind
/// boundary.
///
/// Three rules keep that from becoming a guess:
///
/// * only text **after the first colon** is scanned — the envelope's own kind is
///   already explained by [`reason_note`], and it is not "inside" itself;
/// * scanning **stops at `last=`**, because everything after it is the *previous*
///   observation's stored reason (`nat_residual: …; last=nat_drift: …`) and
///   glossing it would describe a fact this read cannot see;
/// * of the kinds still named, the **last** one wins, because the gateway nests
///   outer-first: the rightmost named kind is the most specific fact. `None` when
///   the message names none — the outer note already stands on its own.
pub fn nested_reason_note(reason: &str) -> Option<(&'static str, &'static str)> {
    let (_, rest) = reason.split_once(':')?;
    // Everything after `last=` is the *stored* reason: a previous observation's
    // fact, not this one's, so it is never glossed as part of this read.
    let rest = rest.split("last=").next().unwrap_or(rest);
    // The deepest word wins, and depth here is wire order: the gateway nests
    // outer-first, so the last explained kind named at a boundary in `rest` is the
    // most specific fact this message carries.
    let mut best: Option<(usize, &'static str, &'static str)> = None;
    for (prefix, note) in REASON_NOTES.iter() {
        let Some(at) = mention_index(rest, prefix) else {
            continue;
        };
        // Keep the longest name at a given position, so `source_validation_state`
        // never shadows `source_validation_state_no_namespace`.
        if best.is_none_or(|(index, best_kind, _)| {
            at > index || (at == index && prefix.len() > best_kind.len())
        }) {
            best = Some((at, prefix, note));
        }
    }
    best.map(|(_, kind, note)| (kind, note))
}

/// Where `kind` is first named at a kind boundary, or `None` when it is not.
fn mention_index(reason: &str, kind: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(index) = reason[from..].find(kind) {
        let start = from + index;
        if before_boundary(&reason[..start]) && kind_boundary(&reason[start..], kind) {
            return Some(start);
        }
        from = start + kind.len();
    }
    None
}

/// True when the character before a mention is one the gateway's own reason texts
/// use as a separator, so `xforwarding_foreign` is not a mention of
/// `forwarding_foreign`.
fn before_boundary(before: &str) -> bool {
    before.is_empty()
        || before
            .chars()
            .next_back()
            .is_some_and(|c| matches!(c, ':' | ';' | ',' | '(' | '=' | '[') || c.is_whitespace())
}

/// The prefix rule both lookups share: the kind itself, or the kind followed by
/// `:` or a space. A wire reason is emitted as `"kind"`, `"kind: …"` or
/// `"kind …"`, and nothing else is that kind.
fn kind_boundary(reason: &str, kind: &str) -> bool {
    reason == kind
        || reason
            .strip_prefix(kind)
            .is_some_and(|rest| rest.starts_with(':') || rest.starts_with(' '))
}

/// The DHCP counter rows in a fixed order: wire name, label, value.
///
/// Zeros are shown as zeros: v0.3.0 exports in-memory counters only, so a zero
/// means "no such frame was handled since start", not "unobserved".
pub fn dhcp_rows(counters: &DhcpCounters) -> [(&'static str, &'static str, u64); 12] {
    [
        ("discover", "DISCOVER", counters.discover),
        ("request", "REQUEST", counters.request),
        ("decline", "DECLINE", counters.decline),
        ("release", "RELEASE", counters.release),
        ("offers", "OFFER", counters.offers),
        ("acks", "ACK", counters.acks),
        ("naks", "NAK", counters.naks),
        ("other_server", "他方服务器", counters.other_server),
        ("malformed", "畸形帧", counters.malformed),
        ("lease_errors", "租约错误", counters.lease_errors),
        // Its own row, not folded into `naks` or `lease_errors`: quarantine is a
        // policy this operator set, not a lease fault, and the operator has to be
        // able to see the two numbers apart.
        ("quarantined", "隔离丢弃（DISCOVER）", counters.quarantined),
        // Silence is a duty, not a failure: RFC 2131 §4.3.2 makes it a MUST for an
        // unknown INIT-REBOOT client. Folding it into `naks` would report a
        // rejection the client never received, and into `malformed` a server fault
        // that did not happen, so it keeps its own row.
        ("silent", "静默不回应（REQUEST）", counters.silent),
    ]
}

/// The DNS counter rows in a fixed order.
pub fn dns_rows(counters: &DnsCounters) -> [(&'static str, &'static str, u64); 5] {
    [
        ("forwarded", "已转发", counters.forwarded),
        ("servfail", "SERVFAIL", counters.servfail),
        ("rejected", "已拒绝", counters.rejected),
        ("tcp_fallback", "TCP 回退", counters.tcp_fallback),
        ("timeout", "上游超时", counters.timeout),
    ]
}

/// One lease state as this view may label it.
///
/// These are L2 dimension values from the lease state machine, never L1 words:
/// `bound` is not "运行中" and `quarantined` is not "降级". A value the client
/// does not know is shown as `未知` with the raw value named beside it.
pub fn lease_state_label(state: &str) -> (&'static str, bool) {
    match state {
        "bound" => ("已绑定", false),
        "offered" => ("已 Offer，未 ACK", false),
        "quarantined" => ("隔离中（DECLINE）", false),
        _ => (LAN_UNKNOWN, true),
    }
}

/// Which NAT capability the card is looking at.
///
/// The observation's backend dimension is what makes the card readable at all.
/// These shapes must not be collapsed into "NAT is/isn't there":
///
/// * [`NatBackend::NoneForwardOnly`] — the default build's `none` backend: it
///   owns `net.ipv4.ip_forward` and **rewrites nothing**, so `table`/`chain` are
///   empty by design. Reading those empty strings as "NAT is unsupported" would
///   report a capability gap where a supported forward-only profile runs;
/// * [`NatBackend::NoneMasqueradeRefused`] — `none` **with `masquerade = true`**:
///   the plan asks for address rewriting no compiled backend can do, and the
///   gateway refuses `start` by name (`nat_unavailable`). The card must name that
///   as a configuration refusal, not as a broken slice;
/// * [`NatBackend::Netfilter`] — the escape hatch: `table`/`chain`/`rule` and
///   `nft_available` are meaningful words and are shown as readback evidence;
/// * [`NatBackend::Foreign`] — a backend name this build does not know. It is
///   named verbatim with no invented capability, exactly like a foreign state
///   word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NatBackend {
    NoneForwardOnly,
    NoneMasqueradeRefused,
    Netfilter,
    Foreign,
}

/// The card's branch decision, from the observation plus the plan's
/// `masquerade` declaration.
///
/// `masquerade` is `Option<bool>` because the plan is a separate read: when it is
/// absent the card may not claim the `none` backend is refusing anything. The
/// backend names are the gateway's own wire words, never translated.
pub fn nat_backend(nat: &NatStatus, masquerade: Option<bool>) -> NatBackend {
    match nat.backend.as_str() {
        "none" => match masquerade {
            Some(true) => NatBackend::NoneMasqueradeRefused,
            _ => NatBackend::NoneForwardOnly,
        },
        "netfilter" => NatBackend::Netfilter,
        _ => NatBackend::Foreign,
    }
}

/// The card's title. It names both capabilities because they are two different
/// facts: a `none` slice forwards and rewrites nothing, and calling the card
/// "NAT ownership" alone would read as a missing feature rather than a chosen
/// profile.
pub const NAT_CARD_TITLE: &str = "NAT 与转发";

/// Why a `none` slice has no nftables words: a forward-only profile, not a gap.
pub const NAT_NONE_FORWARD_ONLY_NOTE: &str = "本档后端是 none：只转发、不改写地址。表名、链名与 masquerade 规则按设计为空——这是「转发而不改写」这一受支持配置的形状，不是「不支持 NAT」，也不是「规则丢了」。";

/// Why a `none` slice with `masquerade = true` cannot start: the plan and the
/// build disagree, and the gateway refuses `start` before it opens the book.
pub const NAT_NONE_MASQUERADE_NOTE: &str = "本档后端是 none，而配置要求 masquerade：没有任何已编译后端能改写地址，因此 start 会在打开租约账本之前被具名拒绝（nat_unavailable），状态保持已停用。要启动请把 lan.masquerade 设为 false（转发而不改写），或改用带 nat-netfilter 的构建并把 lan.nat_backend 设为 netfilter。";

/// The netfilter escape hatch: the nftables words below are readback evidence.
pub const NAT_NETFILTER_NOTE: &str = "本档后端是 netfilter（逃生舱与测试对照，不是生产默认）：表名、链名、规则与 nft_available 都是回读证据；所有权由回读决定。";

/// A backend word this build does not know is named, and nothing is inferred.
pub const NAT_FOREIGN_BACKEND_NOTE: &str =
    "网关报告的 backend 是本视图不认识的词：原样显示，不推断它的能力，也不把空表读成任何结论。";

/// The note that explains a backend branch, or `None` for an unknown word (the
/// view still names the raw value, and the branch carries no gloss).
pub fn nat_backend_note(backend: NatBackend) -> Option<&'static str> {
    match backend {
        NatBackend::NoneForwardOnly => Some(NAT_NONE_FORWARD_ONLY_NOTE),
        NatBackend::NoneMasqueradeRefused => Some(NAT_NONE_MASQUERADE_NOTE),
        NatBackend::Netfilter => Some(NAT_NETFILTER_NOTE),
        NatBackend::Foreign => None,
    }
}

/// The build's compiled backends, comma separated in report order.
///
/// This is a **build** fact the gateway reports: the default build is exactly
/// `["none"]`, and `netfilter` appears only in a `nat-netfilter` build. An empty
/// list is not "every backend" — it is a fact this observation cannot supply, so
/// it is stated as unknown rather than rendered as an empty set.
pub fn available_backends_text(available: &[String]) -> String {
    if available.is_empty() {
        return "—（网关未报告可用后端）".to_string();
    }
    available.join("，")
}

/// The plan's configured backend, as one labelled row value.
///
/// The two backend facts stay apart: this is what `[lan].nat_backend` asks for,
/// while `available_backends` says what this binary contains. A plan naming
/// `netfilter` in a build without it is a build decision
/// (`nat_backend_not_compiled`), not a host capability.
pub fn nat_backend_row(plan: &LanPlanView) -> String {
    if plan.nat_backend.is_empty() {
        return "—（未报告）".to_string();
    }
    plan.nat_backend.clone()
}

/// The source-validation policy words this view knows.
///
/// `off` names the public-standard audit's `P0-A` reverse-path gap **on purpose**:
/// it is a policy outcome, not missing data, so the card states it rather than
/// omitting the row. It is also what the shipped default, `auto`, resolves to when
/// no ingress is named. `rp_filter` is the check.
pub const SOURCE_VALIDATION_OFF: &str = "off";
pub const SOURCE_VALIDATION_RP_FILTER: &str = "rp_filter";
/// The wire reason kind for "nothing is validated, and the gateway said so".
///
/// Not the policy word: core emits this kind for **both** configurations that end up
/// with no check in place (an explicit `off`, and an `auto` that resolved to `off`
/// because no ingress was named), and all six of the module's reason kinds share the
/// `source_validation_<kind>` shape. Recognising the verdict by this kind is what
/// keeps `auto` from being reported as a foreign policy word.
pub const SOURCE_VALIDATION_OFF_KIND: &str = "source_validation_off";

/// Validate whenever an ingress is named; resolve against the ingress list.
///
/// A third configured word, and it is not a fourth *state*: `auto` resolves to
/// `rp_filter` with a usable ingress and to `off` without one, so the observation
/// never reports `auto` as a verdict — only the configuration does.
pub const SOURCE_VALIDATION_AUTO: &str = "auto";

/// Which state source validation is actually in, decided by the **strict bit**.
///
/// The branch key is `source_validation_strict`, never the policy word, and that is
/// the whole point of the field: `rp_filter` is what was *asked for*, and the
/// kernel's effective value is `max(conf.<if>, conf.all)`, so a per-interface `1`
/// under a namespace-wide `2` protects nothing. A view that read the policy word
/// would print "protected" over exactly that shape.
///
/// The two `strict == false` arms are different facts and are separated by the
/// reason word, not by guesswork:
///
/// * `Off` — nothing is validated and `strict` is false because no check is in
///   place: an explicit `off`, or `auto` resolved to `off` with no ingress named.
///   The gap is named (P0-A), never rendered as unknown or as protection.
/// * `Unenforced` — `rp_filter` is configured and `strict` is false: drift, an
///   override, an unconfigured policy, or an unreadable sysctl. Which one it is,
///   is the reason's job.
///
/// A policy word this view does not know gets its own branch: its resources are
/// not interpreted, and no capability is invented for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceValidation {
    /// `off`: no writes, and the reverse-path gap is stated.
    Off,
    /// `rp_filter` and every interface of this epoch reads effectively strict.
    Strict,
    /// `rp_filter` and the protection is **not** in place right now.
    Unenforced,
    /// A policy word outside this view's vocabulary.
    Foreign,
}

/// The branch for one observation: the **strict bit** decides, the policy word only
/// decides whether this view knows the word at all.
///
/// Three configured words reach this function (`auto`, `rp_filter`, `off`), and
/// they are *not* three states: `auto` resolves inside core, so an `auto` slice
/// that names no ingress reports exactly what an `off` slice reports. The strict
/// bit is therefore the only branch key, and the `off` verdict is recognised by the
/// reason word the gateway itself emitted — the same kind boundary `reason_note`
/// applies — because "configured off" and "auto resolved to off" are one state with
/// two configurations, and printing either as *unenforced* would tell the operator
/// to chase a protection nobody asked for.
pub fn source_validation(nat: &NatStatus) -> SourceValidation {
    match nat.source_validation.as_str() {
        SOURCE_VALIDATION_AUTO | SOURCE_VALIDATION_OFF | SOURCE_VALIDATION_RP_FILTER => {
            if nat.source_validation_strict {
                SourceValidation::Strict
            } else if nat
                .source_validation_reason
                .starts_with(SOURCE_VALIDATION_OFF_KIND)
            {
                // The gateway's own word: nothing is validated, and it said so.
                SourceValidation::Off
            } else {
                SourceValidation::Unenforced
            }
        }
        _ => SourceValidation::Foreign,
    }
}

/// The card's own heading for the branch: one word per fact, never a shared one.
pub fn source_validation_label(branch: SourceValidation) -> &'static str {
    match branch {
        SourceValidation::Off => "未启用（off，或 auto 未解析出可用 ingress）",
        SourceValidation::Strict => "已生效（本切片写成的接口此刻读回生效 strict）",
        SourceValidation::Unenforced => "未生效（配置要求了，此刻不成立）",
        SourceValidation::Foreign => "未知策略词",
    }
}

/// The interfaces this slice's epoch made strict, or the reason there are none.
///
/// The list is the **epoch's**, not the configured one, so an empty list beside a
/// configured `rp_filter` is meaningful rather than an empty cell: it is the named
/// gap `source_validation_unconfigured` (`apply` refuses it), or a slice that has
/// not started yet. The value never infers a set from configuration.
pub fn source_validation_interfaces_text(nat: &NatStatus) -> String {
    if nat.source_validation_interfaces.is_empty() {
        return "—（本切片尚未把任何接口写成 strict）".to_string();
    }
    nat.source_validation_interfaces.join("，")
}

/// Why `off` is not "unknown", said where an operator meets it.
pub const SOURCE_VALIDATION_OFF_NOTE: &str = "未启用源地址校验：本网关不校验转发流量的源地址，从 WAN 侧带伪造 LAN 源地址到达的帧会被原样转发。这是公开标准审计 v2 的 P0-A 缺口被明示接受的状态，也是出厂默认 auto 在未命名 wan_interface 时的解析结果（显式写 off 得到同一档）。它是「选定了不开启」，不是「没有数据」，也不是故障：因此这一档仍报 strict=false 并具名原因，既不隐藏这一行，也不把它读成受保护。";

/// Why a configured policy can be `strict = false`, and what each cause means.
pub const SOURCE_VALIDATION_UNENFORCED_NOTE: &str = "配置要求 rp_filter，但此刻并非每一个接口都生效 strict：判据是内核的生效值 max(conf.<if>, conf.all) 回读，不是配置文件。具体是哪一种（drift／override／unconfigured／unreadable）由 reason 具名，本视图不替它猜。strict=false 期间不要读成受保护：这正是本字段存在的理由。";

/// The escape hatch's word for `rp_filter`.
pub const SOURCE_VALIDATION_STRICT_NOTE: &str = "已生效：本切片把 wan_interface 命名的 WAN 入口写成 rp_filter=1，且此刻每一个都读回生效 strict（内核生效值 max(conf.<接口>, conf.all)，conf.all 未以 loose 压过接口值）。被丢弃的包不会出现在任何计数器里——实测 strict 丢弃只让 InReceives +1，InAddrErrors/InDiscards 与接口 drop 计数全为 0，所以证据只能是回读的生效 sysctl 值，不是计数。LAN 入口与 lo 永远不写：被路由的 LAN 客户端反向路径本就不对称。";

/// A policy word this build does not know: named, never interpreted.
pub const SOURCE_VALIDATION_FOREIGN_NOTE: &str = "网关报告的 source_validation 是本视图不认识的词：原样显示，不推断它是否提供保护，也不把 strict=false 读成任何结论。";

/// The note for one branch, or `None` for an unknown word (the raw value is still
/// printed beside it).
pub fn source_validation_note(branch: SourceValidation) -> Option<&'static str> {
    match branch {
        SourceValidation::Off => Some(SOURCE_VALIDATION_OFF_NOTE),
        SourceValidation::Strict => Some(SOURCE_VALIDATION_STRICT_NOTE),
        SourceValidation::Unenforced => Some(SOURCE_VALIDATION_UNENFORCED_NOTE),
        SourceValidation::Foreign => None,
    }
}

/// The plan's configured policy and ingress list, as one labelled row value.
///
/// Both halves are configuration and the row says so: `rp_filter` here is the
/// request, never a claim that an interface was written or is strict. A
/// `rp_filter` with no ingress is called out as the named gap, because that
/// combination reads as "validation configured" to anyone skimming the plan while
/// `apply` will refuse to start it.
pub fn source_validation_row(plan: &LanPlanView) -> String {
    let policy = if plan.source_validation.is_empty() {
        "—（未报告）".to_string()
    } else {
        plan.source_validation.clone()
    };
    // The configured word and the resolved one are two facts, and the row shows
    // both: `auto` alone cannot tell an operator whether a check will be attempted,
    // and the resolved word alone would hide that nothing was asked for directly.
    let resolved = if plan.source_validation_resolved.is_empty() {
        "—（未报告）".to_string()
    } else if plan.source_validation_resolved == plan.source_validation {
        String::new()
    } else {
        format!(" → 解析为 {}", plan.source_validation_resolved)
    };
    let ingress = if plan.wan_interfaces.is_empty() {
        "—（未声明 ingress）".to_string()
    } else {
        plan.wan_interfaces.join("，")
    };
    // `rp_filter` with no usable ingress is the named gap `apply` refuses. `auto`
    // with no ingress is *not* the gap: it resolves to `off`, which is a supported
    // configuration rather than a half-configured gateway.
    let gap = if plan.source_validation == SOURCE_VALIDATION_RP_FILTER
        && plan.wan_interfaces.is_empty()
    {
        "；这是具名缺口 source_validation_unconfigured：策略开着却没有接口可写，start 会被拒绝"
    } else {
        ""
    };
    format!("{policy}{resolved}；ingress：{ingress}{gap}")
}

/// What the NAT card says about `forwarding_owner`, the record's owner.
///
/// Three facts, three answers, and the two `None` shapes are deliberately not
/// one: "no record names an owner" is the clean absent case, while "this
/// observation could not produce an owner" is what a `需恢复` record reason
/// looks like. The card has the reason too, so it can say which one it is —
/// but it must never turn either into an empty cell, and it must never turn
/// `Some` into a claim that this *instance* set the sysctl. `owned` is that
/// claim, and it stays `false` on a forward-only backend whatever the record says.
pub fn forwarding_owner_text(owner: &Option<String>, reason: &str) -> String {
    match owner {
        Some(owner) if !owner.is_empty() => owner.clone(),
        // A record that names an owner it cannot parse is not "no owner": this
        // view prints the reason verbatim and says which half it could not read.
        Some(_) => "—（记录给出的 owner 为空，按不可读处理；原因见 reason）".to_string(),
        None if reason.starts_with("forwarding_") => {
            "—（本次观测没有得出 owner；记录属于他人、是旧式裸文件或读不出，具体见 reason）"
                .to_string()
        }
        None => "—（命名空间没有指向本切片的转发记录：ip_forward 的 1 不是本实例写的）".to_string(),
    }
}

/// Leases in a stable order: by address, then by client key. The gateway returns
/// a snapshot, and an ordered table is what makes two reads comparable without
/// inventing a sort control for a list this short.
pub fn ordered_leases(leases: &[Lease]) -> Vec<Lease> {
    let mut ordered = leases.to_vec();
    ordered.sort_by(|a, b| {
        (a.address.as_str(), a.client.as_str()).cmp(&(b.address.as_str(), b.client.as_str()))
    });
    ordered
}

/// The plan projection as labelled rows, in the order the contract lists them.
/// `lease_path` and `dns_listen` are configuration facts: they are shown as
/// configuration and never as evidence that a path was written or a port bound.
pub fn plan_rows(plan: &LanPlanView) -> Vec<(&'static str, String)> {
    vec![
        ("interface（LAN 侧接口）", plan.interface.clone()),
        ("gateway（网关地址）", plan.gateway.clone()),
        ("prefixlen", plan.prefixlen.to_string()),
        ("lan_cidr", plan.lan_cidr.clone()),
        ("pool_start", plan.pool_start.clone()),
        ("pool_end", plan.pool_end.clone()),
        ("pool_capacity（地址数）", plan.pool_capacity.to_string()),
        ("lease_seconds（租期）", plan.lease_seconds.to_string()),
        (
            "offer_seconds（OFFER 保留）",
            plan.offer_seconds.to_string(),
        ),
        ("dns_listen（LAN 侧 DNS）", plan.dns_listen.clone()),
        (
            "dns_upstreams（仅 LAN 客户端）",
            if plan.dns_upstreams.is_empty() {
                "—（未声明）".to_string()
            } else {
                plan.dns_upstreams.join("，")
            },
        ),
        (
            "masquerade（是否要求地址改写）",
            // A *declaration*, scoped to the backend in both branches: whether a
            // rule exists is the backend's readback, and a config projection that
            // claimed a table from this flag would be reporting an observation it
            // never made. The `false` branch needs the scope too, or "no rewrite"
            // would read as a property of this field alone.
            if plan.masquerade {
                "已声明（要求改写；真正的改写由 nat_backend 决定，本字段本身不建立任何规则）"
                    .to_string()
            } else {
                "未声明（不要求改写，因此不建立 masquerade 规则；是否改写同样由 nat_backend 决定，本字段只表达要求）"
                    .to_string()
            },
        ),
        // The configured backend is a plan fact; whether this build *contains* it
        // is `available_backends` on the NAT observation. Keeping them apart is
        // what stops "configured netfilter" from reading as "netfilter is
        // available", and it is why `masquerade` above may not claim a table.
        ("nat_backend（配置的后端）", nat_backend_row(plan)),
        ("lease_path（配置文件所有，只读）", plan.lease_path.clone()),
        // The *namespace's* record, not this slice's: one file describes one
        // `net.ipv4.ip_forward`, and the slice that owns it is named inside it.
        // Configuration again, so the row says what it is and claims nothing
        // about the file's existence or its contents.
        (
            "forwarding_state_path（命名空间转发记录，配置文件所有）",
            forwarding_state_path_row(plan),
        ),
        // Configuration, both halves, and the row says which is which: the policy
        // word is the *request*, and `rp_filter` with no ingress is the named gap
        // `apply` refuses rather than a plan that would protect anything.
        (
            "source_validation（配置的源地址校验策略）",
            source_validation_row(plan),
        ),
    ]
}

/// The plan's forwarding-record path, as one labelled row value.
///
/// Two refusals live in this function. An empty path is named as unreported
/// rather than rendered as an empty cell. And the pre-global `<lease_path>`
/// spelling is called out as *not* the record: that per-slice file is a shape
/// this build refuses (`forwarding_legacy_baseline`), so a view that printed it
/// under a "record" label would tell the operator their baseline lives somewhere
/// the gateway will not read.
pub fn forwarding_state_path_row(plan: &LanPlanView) -> String {
    if plan.forwarding_state_path.is_empty() {
        return "—（未报告）".to_string();
    }
    if plan.forwarding_state_path == plan.lease_path {
        return format!(
            "{} — 这是租约账本的拼写，不是转发记录：记录每个网络命名空间化身一份（默认名带 inode 与 cookie），由 lan.forwarding_state_path 给出",
            plan.forwarding_state_path
        );
    }
    plan.forwarding_state_path.clone()
}

#[cfg(target_arch = "wasm32")]
mod http {
    use super::*;
    use crate::api::{ApiFailure, json};
    use gloo_net::http::Request;

    fn bearer(token: &str) -> String {
        format!("Bearer {token}")
    }

    /// `GET /api/v1/lan/status`
    pub async fn status(token: &str) -> Result<LanStatus, ApiFailure> {
        json(
            Request::get("/api/v1/lan/status")
                .header("Authorization", &bearer(token))
                .build()
                .expect("lan status request"),
        )
        .await
    }

    /// `GET /api/v1/lan/config` — the plan projection; there is no write verb.
    pub async fn config(token: &str) -> Result<LanConfig, ApiFailure> {
        json(
            Request::get("/api/v1/lan/config")
                .header("Authorization", &bearer(token))
                .build()
                .expect("lan config request"),
        )
        .await
    }

    /// `GET /api/v1/lan/leases` — read-only lease evidence.
    pub async fn leases(token: &str) -> Result<LanLeases, ApiFailure> {
        json(
            Request::get("/api/v1/lan/leases")
                .header("Authorization", &bearer(token))
                .build()
                .expect("lan leases request"),
        )
        .await
    }

    /// `POST /api/v1/lan/start` — no knobs exist, so no body is sent. The gateway
    /// refuses any field it would ignore, and an absent body is the honest form.
    pub async fn start(token: &str) -> Result<LanStatus, ApiFailure> {
        json(
            Request::post("/api/v1/lan/start")
                .header("Authorization", &bearer(token))
                .build()
                .expect("lan start request"),
        )
        .await
    }

    /// `POST /api/v1/lan/stop` — unbind first, then release NAT.
    pub async fn stop(token: &str) -> Result<LanStatus, ApiFailure> {
        json(
            Request::post("/api/v1/lan/stop")
                .header("Authorization", &bearer(token))
                .build()
                .expect("lan stop request"),
        )
        .await
    }
}

#[cfg(target_arch = "wasm32")]
pub use http::{config, leases, start, status, stop};

#[cfg(test)]
mod tests {
    use super::*;

    /// A running slice on the **netfilter escape hatch**, as
    /// `GET /api/v1/lan/status` reports it. Built as JSON so the test also pins
    /// the wire shape the gateway actually emits — `backend` and
    /// `available_backends` included, because a status without them must fail to
    /// decode rather than let the view guess a backend from empty strings.
    pub(crate) const RUNNING: &str = r#"{
        "schema_version": 1,
        "captured_at": "2026-12-10T08:00:00Z",
        "source_revision": "loimi-0.3.0",
        "state": "运行中",
        "reason": "lan_running",
        "plan": {
            "interface": "eth1", "gateway": "10.14.0.1", "prefixlen": 24,
            "lan_cidr": "10.14.0.0/24", "pool_start": "10.14.0.100",
            "pool_end": "10.14.0.120", "pool_capacity": 21,
            "lease_seconds": 600, "offer_seconds": 60,
            "dns_listen": "10.14.0.1:53", "dns_upstreams": ["192.0.2.53:53"],
            "masquerade": true, "nat_backend": "netfilter",
            "lease_path": "/var/lib/loimi/leases.toml",
            "forwarding_state_path": "/run/loimi/forwarding-4026531833-14330.toml",
            "source_validation": "rp_filter",
            "source_validation_resolved": "rp_filter",
            "wan_interfaces": ["wan0"]
        },
        "nat": {
            "backend": "netfilter", "available_backends": ["none", "netfilter"],
            "state": "运行中", "table": "loimi", "chain": "lan_postrouting",
            "rule": "ip saddr 10.14.0.0/24 oifname != \"eth1\" masquerade",
            "forwarding": "1", "reason": "nat_owned_table_present",
            "owned": true, "nft_available": true,
            "forwarding_owner": "0123456789abcdef",
            "source_validation": "rp_filter",
            "source_validation_interfaces": ["wan0"],
            "source_validation_strict": true,
            "source_validation_reason": "source_validation_strict: effective rp_filter is 1 on conf.wan0.rp_filter=1 with conf.all 0"
        },
        "dhcp": {"discover": 3, "request": 2, "decline": 0, "release": 0,
                 "offers": 3, "acks": 2, "naks": 0, "other_server": 0,
                 "malformed": 0, "lease_errors": 0, "quarantined": 1, "silent": 2},
        "dns": {"forwarded": 5, "servfail": 1, "rejected": 2,
                "tcp_fallback": 0, "timeout": 0},
        "leases": {"capacity": 21, "offered": 0, "bound": 2,
                   "quarantined": 0, "free": 19},
        "restored": 1
    }"#;

    /// The **default build's** profile: `nat_backend = "none"` and
    /// `masquerade = false`, i.e. "forward without rewriting". The nftables words
    /// are empty and `nft_available` is false **by design**; this fixture is the
    /// one that would catch a view reading an empty table as "NAT unsupported".
    pub(crate) const NONE_FORWARD_ONLY: &str = r#"{
        "schema_version": 1,
        "captured_at": "2026-12-10T08:00:00Z",
        "source_revision": "loimi-0.3.0",
        "state": "运行中",
        "reason": "lan_running",
        "plan": {
            "interface": "eth1", "gateway": "10.14.0.1", "prefixlen": 24,
            "lan_cidr": "10.14.0.0/24", "pool_start": "10.14.0.100",
            "pool_end": "10.14.0.120", "pool_capacity": 21,
            "lease_seconds": 600, "offer_seconds": 60,
            "dns_listen": "10.14.0.1:53", "dns_upstreams": ["192.0.2.53:53"],
            "masquerade": false, "nat_backend": "none",
            "lease_path": "/var/lib/loimi/leases.toml",
            "forwarding_state_path": "/run/loimi/forwarding-4026531833-14330.toml",
            "source_validation": "rp_filter",
            "source_validation_resolved": "rp_filter",
            "wan_interfaces": ["wan0"]
        },
        "nat": {
            "backend": "none", "available_backends": ["none"],
            "state": "运行中", "table": "", "chain": "", "rule": null,
            "forwarding": "1", "reason": "nat_forwarding_owned",
            "owned": false, "nft_available": false,
            "forwarding_owner": "0123456789abcdef",
            "source_validation": "off",
            "source_validation_interfaces": [],
            "source_validation_strict": false,
            "source_validation_reason": "source_validation_off: lan.source_validation = \"off\" states that this gateway does not verify source addresses; the reverse-path gap of the public-standard audit (P0-A) applies"
        },
        "dhcp": {"discover": 1, "request": 1, "decline": 0, "release": 0,
                 "offers": 1, "acks": 1, "naks": 0, "other_server": 0,
                 "malformed": 0, "lease_errors": 0, "quarantined": 0, "silent": 0},
        "dns": {"forwarded": 0, "servfail": 0, "rejected": 0,
                "tcp_fallback": 0, "timeout": 0},
        "leases": {"capacity": 21, "offered": 0, "bound": 1,
                   "quarantined": 0, "free": 20},
        "restored": 0
    }"#;

    /// The default build **with `masquerade = true`**: the plan asks for
    /// rewriting no compiled backend can do, so the slice is `已停用` and
    /// `start` is refused before the book opens. Distinct from the profile above
    /// because only this one is a configuration refusal, and from a broken slice
    /// because nothing is damaged.
    pub(crate) const NONE_MASQUERADE_REFUSED: &str = r#"{
        "schema_version": 1,
        "captured_at": "2026-12-10T08:00:00Z",
        "source_revision": "loimi-0.3.0",
        "state": "已停用",
        "reason": "nat_unavailable",
        "plan": {
            "interface": "eth1", "gateway": "10.14.0.1", "prefixlen": 24,
            "lan_cidr": "10.14.0.0/24", "pool_start": "10.14.0.100",
            "pool_end": "10.14.0.120", "pool_capacity": 21,
            "lease_seconds": 600, "offer_seconds": 60,
            "dns_listen": "10.14.0.1:53", "dns_upstreams": ["192.0.2.53:53"],
            "masquerade": true, "nat_backend": "none",
            "lease_path": "/var/lib/loimi/leases.toml",
            "forwarding_state_path": "/run/loimi/forwarding-4026531833-14330.toml",
            "source_validation": "rp_filter",
            "source_validation_resolved": "rp_filter",
            "wan_interfaces": ["wan0"]
        },
        "nat": {
            "backend": "none", "available_backends": ["none"],
            "state": "已停用",
            "table": "", "chain": "", "rule": null, "forwarding": "0",
            "reason": "nat_unavailable: backend=\"none\" cannot masquerade; set lan.masquerade = false or install a NAT backend",
            "owned": false, "nft_available": false,
            "forwarding_owner": null,
            "source_validation": "rp_filter",
            "source_validation_interfaces": [],
            "source_validation_strict": false,
            "source_validation_reason": "source_validation_unconfigured: no lan.wan_interface names the ingress this gateway's untrusted traffic arrives on, so no interface can be made strict (apply refuses this plan) and the reverse-path gap (P0-A) stands"
        },
        "dhcp": {"discover": 0, "request": 0, "decline": 0, "release": 0,
                 "offers": 0, "acks": 0, "naks": 0, "other_server": 0,
                 "malformed": 0, "lease_errors": 0, "quarantined": 0, "silent": 0},
        "dns": {"forwarded": 0, "servfail": 0, "rejected": 0,
                "tcp_fallback": 0, "timeout": 0},
        "leases": {"capacity": 21, "offered": 0, "bound": 0,
                   "quarantined": 0, "free": 21},
        "restored": 0
    }"#;

    pub(crate) fn decode(text: &str) -> LanStatus {
        serde_json::from_str(text).expect("the fixture is the gateway's shape")
    }

    #[test]
    fn the_status_fixture_decodes_the_whole_wire_shape() {
        let status = decode(RUNNING);
        assert_eq!(status.schema_version, 1);
        assert_eq!(status.captured_at, "2026-12-10T08:00:00Z");
        assert_eq!(status.state, "运行中");
        assert_eq!(status.reason, "lan_running");
        let plan = status
            .plan
            .clone()
            .expect("a configured slice carries its plan");
        assert_eq!(plan.gateway, "10.14.0.1");
        assert_eq!(plan.pool_capacity, 21);
        assert_eq!(plan.dns_upstreams, vec!["192.0.2.53:53".to_string()]);
        assert!(plan.masquerade);
        assert_eq!(plan.nat_backend, "netfilter");
        let nat = status
            .nat
            .clone()
            .expect("a configured slice carries NAT evidence");
        assert_eq!(nat.state, "运行中");
        assert_eq!(nat.backend, "netfilter");
        assert_eq!(
            nat.available_backends,
            vec!["none".to_string(), "netfilter".to_string()]
        );
        assert_eq!(nat.table, "loimi");
        assert!(nat.owned);
        assert_eq!(nat.forwarding.as_deref(), Some("1"));
        assert_eq!(status.dhcp.acks, 2);
        assert_eq!(status.dns.servfail, 1);
        assert_eq!(status.leases.bound, 2);
        assert_eq!(status.leases.free, 19);
        assert_eq!(status.restored, 1);
        assert_eq!(crate::api::require_schema(&status), Ok(()));
    }

    #[test]
    fn the_backend_dimension_is_required_so_a_reader_never_guesses_from_empty_strings() {
        // The new fields are not `#[serde(default)]`: a status without them must
        // fail to decode, or the card would have to infer a backend from an empty
        // `table` — the exact reading this dimension exists to forbid.
        for missing in [
            r#""backend": "netfilter", "#,
            r#", "available_backends": ["none", "netfilter"]"#,
        ] {
            let text = RUNNING.replace(missing, "");
            assert_ne!(text, RUNNING, "the fixture carries {missing}");
            assert!(
                serde_json::from_str::<LanStatus>(&text).is_err(),
                "a status without {missing} must not decode"
            );
        }
        // Same rule for the plan's own backend field.
        let no_plan_backend = RUNNING.replace(r#""nat_backend": "netfilter","#, "");
        assert_ne!(no_plan_backend, RUNNING);
        assert!(serde_json::from_str::<LanStatus>(&no_plan_backend).is_err());
    }

    #[test]
    fn the_forwarding_record_fields_decode_the_whole_wire_shape_or_fail() {
        // `forwarding_owner` is `Option` but **not optional**: the key must be
        // present, because a decoder that defaulted it would make a gateway that
        // cannot read the record indistinguishable from one with no record. `null`
        // still decodes to `None` — that is the gateway saying "no owner here".
        let status = decode(RUNNING);
        assert_eq!(
            status.nat.expect("a NAT observation").forwarding_owner,
            Some("0123456789abcdef".to_string())
        );
        let refused = decode(NONE_MASQUERADE_REFUSED);
        assert_eq!(
            refused.nat.expect("a NAT observation").forwarding_owner,
            None
        );
        // A missing *key* is a shape this client does not understand.
        let no_owner_field = RUNNING.replace(
            r#",
            "forwarding_owner": "0123456789abcdef""#,
            "",
        );
        assert_ne!(
            no_owner_field, RUNNING,
            "the fixture carries the owner field"
        );
        let error = serde_json::from_str::<LanStatus>(&no_owner_field)
            .expect_err("a status without forwarding_owner must not decode");
        assert!(
            error.to_string().contains("forwarding_owner"),
            "the decode failure names the missing key: {error}"
        );
        // A `null` value is a reported absence, not a decode failure.
        let null_owner = RUNNING.replace(
            r#""forwarding_owner": "0123456789abcdef""#,
            r#""forwarding_owner": null"#,
        );
        assert_eq!(
            decode(&null_owner)
                .nat
                .expect("a NAT observation")
                .forwarding_owner,
            None
        );
        // And the plan's record path is required too: it is a configuration fact
        // the view renders, so a projection without it is an unknown shape.
        let no_plan_path = RUNNING.replace(
            r#""forwarding_state_path": "/run/loimi/forwarding-4026531833-14330.toml""#,
            "",
        );
        assert_ne!(no_plan_path, RUNNING);
        assert!(serde_json::from_str::<LanStatus>(&no_plan_path).is_err());
    }

    #[test]
    fn the_owner_row_names_which_of_the_two_absences_it_is() {
        // `None` is two different readings and the card may not collapse them:
        // "the namespace has no record pointing at this slice" is the clean
        // absent case, while a `forwarding_*` reason means *this observation* could
        // not produce an owner (foreign, pre-global, unreadable). The reason word
        // is what separates them, so the helper reads it.
        let absent = forwarding_owner_text(&None, "nat_forwarding_owned");
        assert!(absent.contains("没有"), "{absent}");
        assert!(absent.contains("不是本实例写的"), "{absent}");
        let unreadable = forwarding_owner_text(
            &None,
            "forwarding_state_unreadable: forwarding_state: /run/loimi/forwarding.toml: ...",
        );
        assert!(unreadable.contains("没有得出 owner"), "{unreadable}");
        assert!(unreadable.contains("reason"), "{unreadable}");
        assert_ne!(absent, unreadable, "the two absences are not one sentence");
        // An owner this view can read is printed verbatim: it is the lease digest
        // the record names, and paraphrasing it would hide which slice holds it.
        assert_eq!(
            forwarding_owner_text(&Some("0123456789abcdef".into()), "nat_forwarding_owned"),
            "0123456789abcdef"
        );
        // An empty owner inside a record is not "no record": it is a record this
        // view cannot use, and the card says so rather than printing a blank cell.
        let empty = forwarding_owner_text(&Some(String::new()), "forwarding_foreign");
        assert!(empty.contains("owner 为空"), "{empty}");
        assert!(empty.contains("不可读"), "{empty}");
    }

    #[test]
    fn the_plan_record_row_never_reads_as_a_lease_book() {
        // The record is one per namespace. Two spellings would mislead in opposite
        // directions, so both are refused: an empty path is named as unreported,
        // and a path that *is* the lease book is called out as the pre-global shape
        // this build refuses rather than adopted as the record.
        let plan = decode(RUNNING).plan.expect("a plan");
        // The derived default: both numbers in the name, because the inode alone is
        // reused inside one boot (B8) and `/run` outlives the namespace.
        assert_eq!(
            forwarding_state_path_row(&plan),
            "/run/loimi/forwarding-4026531833-14330.toml"
        );
        let mut bare = plan.clone();
        bare.forwarding_state_path = String::new();
        assert!(forwarding_state_path_row(&bare).contains("未报告"));
        let mut legacy = plan;
        legacy.forwarding_state_path = legacy.lease_path.clone();
        let row = forwarding_state_path_row(&legacy);
        assert!(row.contains("不是转发记录"), "{row}");
        assert!(row.contains("每个网络命名空间化身一份"), "{row}");
        // The reason the naming matters: two incarnations of one inode are two
        // paths, so the row may not stop at "one per namespace".
        assert!(row.contains("inode") && row.contains("cookie"), "{row}");
    }

    #[test]
    fn the_source_validation_branch_reads_the_strict_bit_and_never_the_policy_word() {
        // The kernel's effective value is `max(conf.<if>, conf.all)`, so a
        // per-interface `1` under a namespace-wide `2` is **not** strict. The policy
        // word says what was asked for; only `strict` says what is in place. The
        // decisive case is therefore the pair (policy = rp_filter, strict = false),
        // which a view branching on the word would print as protected.
        let mut nat = decode(RUNNING).nat.expect("a NAT observation");
        assert_eq!(nat.source_validation, SOURCE_VALIDATION_RP_FILTER);
        assert!(nat.source_validation_strict);
        assert_eq!(source_validation(&nat), SourceValidation::Strict);
        // Same configured policy, protection not in place: a different branch.
        nat.source_validation_strict = false;
        nat.source_validation_reason = "source_validation_override: conf.all.rp_filter is 2".into();
        assert_eq!(source_validation(&nat), SourceValidation::Unenforced);
        assert_ne!(
            source_validation_label(SourceValidation::Strict),
            source_validation_label(SourceValidation::Unenforced),
            "protected and not-protected may not share a verdict word"
        );
        // `off` is a policy outcome — the shipped default `auto` resolves to it when
        // no ingress is named — and it is not the same fact as a
        // configured-but-unenforced one.
        let forward_only = decode(NONE_FORWARD_ONLY).nat.expect("a NAT observation");
        assert_eq!(forward_only.source_validation, SOURCE_VALIDATION_OFF);
        assert_eq!(source_validation(&forward_only), SourceValidation::Off);
        assert_ne!(
            source_validation_label(SourceValidation::Off),
            source_validation_label(SourceValidation::Unenforced)
        );
        // `off` still carries a reason, and that reason names the gap on purpose:
        // silence is not an evidence form, so "no validation" is stated. The reason
        // begins with the module's own kind, `source_validation_off`, so the note
        // table needs no special case for "the policy word is the kind".
        assert!(!forward_only.source_validation_reason.is_empty());
        assert!(
            forward_only
                .source_validation_reason
                .starts_with(SOURCE_VALIDATION_OFF_KIND)
        );
        assert!(
            reason_note(&forward_only.source_validation_reason)
                .expect("the `off` reason is explained")
                .contains("P0-A")
        );
        assert!(
            source_validation_note(SourceValidation::Off)
                .unwrap()
                .contains("P0-A")
        );
        // `auto` is a third *configured* word and not a fourth state: it resolves
        // inside core, so an `auto` slice naming no ingress reports exactly what an
        // `off` slice reports, and the observation never carries `auto` as a verdict.
        // The `off` verdict is therefore recognised by the gateway's **reason kind**,
        // `source_validation_off`, which is the same kind an explicit `off` emits.
        nat.source_validation = SOURCE_VALIDATION_AUTO.into();
        nat.source_validation_strict = false;
        nat.source_validation_reason = format!(
            "{SOURCE_VALIDATION_OFF_KIND}: lan.source_validation = \"off\" states that \
                     this gateway does not verify source addresses"
        );
        assert_eq!(source_validation(&nat), SourceValidation::Off);
        // The same configured word resolved the other way is strict…
        nat.source_validation_strict = true;
        nat.source_validation_reason = "source_validation_strict: effective rp_filter is 1".into();
        assert_eq!(source_validation(&nat), SourceValidation::Strict);
        // …and asked for but not in place is unenforced: the verdict follows the bit
        // and the reason kind, never the configuration word.
        nat.source_validation_strict = false;
        nat.source_validation_reason = "source_validation_override: conf.all.rp_filter is 2".into();
        assert_eq!(source_validation(&nat), SourceValidation::Unenforced);
        // The `off` kind must not be read as unenforced: nobody asked for a
        // protection, so there is no debt to chase — that is the `Off` arm.
        nat.source_validation_reason = "source_validation_off: …".into();
        assert_eq!(source_validation(&nat), SourceValidation::Off);
        // A word this view does not know gets its own branch and no gloss.
        nat.source_validation = "ebpf".into();
        assert_eq!(source_validation(&nat), SourceValidation::Foreign);
        assert_eq!(source_validation_note(SourceValidation::Foreign), None);
        assert_eq!(
            nat.source_validation.as_str(),
            "ebpf",
            "the raw word still shows"
        );
    }

    #[test]
    fn an_off_policy_is_stated_never_hidden_and_never_read_as_protected() {
        // `off` must not read as "no data": the row exists, the reason is printed,
        // and the note says it is the accepted P0-A gap rather than a missing value.
        let off = decode(NONE_FORWARD_ONLY).nat.expect("a NAT observation");
        let note = source_validation_note(SourceValidation::Off).expect("a note");
        assert!(note.contains("P0-A"), "{note}");
        assert!(note.contains("不是「没有数据」"), "{note}");
        assert!(note.contains("不把它读成受保护"), "{note}");
        // It must say how a slice gets here, or an operator would read the gap as
        // an installation mistake: the default is `auto`, and `auto` resolves to
        // `off` when no ingress is named, so `off` is a *default outcome* rather
        // than itself the default policy word.
        assert!(note.contains("默认"), "{note}");
        assert!(note.contains("auto"), "{note}");
        assert!(note.contains("wan_interface"), "{note}");
        // The interfaces row states the epoch's set rather than an empty cell.
        assert!(source_validation_interfaces_text(&off).contains("尚未"));
        // And a configured policy with no usable interface is the *named gap*, not
        // an empty list to skip: `apply` refuses it.
        let refused = decode(NONE_MASQUERADE_REFUSED)
            .nat
            .expect("a NAT observation");
        assert_eq!(
            refused.source_validation_reason.split(':').next(),
            Some("source_validation_unconfigured")
        );
        assert!(source_validation_interfaces_text(&refused).contains("尚未"));
        // The unenforced note refuses to guess which cause it is: the reason names
        // it, and the view must not substitute one for another.
        let unenforced = source_validation_note(SourceValidation::Unenforced).expect("a note");
        for cause in ["drift", "override", "unconfigured", "unreadable"] {
            assert!(unenforced.contains(cause), "{cause}: {unenforced}");
        }
        assert!(unenforced.contains("不要读成受保护"), "{unenforced}");
    }

    #[test]
    fn the_plan_names_the_policy_as_a_request_and_flags_the_named_gap() {
        // The plan's policy word is configuration: `rp_filter` there never claims an
        // interface was written. The gap combination (policy on, no ingress) is
        // called out because `apply` will refuse it, and a plan that silently
        // omitted the emptiness would read as "validation configured".
        let plan = decode(RUNNING).plan.expect("a plan");
        let row = source_validation_row(&plan);
        assert!(row.starts_with(SOURCE_VALIDATION_RP_FILTER), "{row}");
        assert!(row.contains("ingress：wan0"), "{row}");
        assert!(
            !row.contains("具名缺口"),
            "a configured ingress is not the gap: {row}"
        );
        // `auto` resolves, and the row shows both words: the configured one alone
        // cannot say whether a check will be attempted.
        let mut auto = plan.clone();
        auto.source_validation = SOURCE_VALIDATION_AUTO.to_string();
        auto.source_validation_resolved = SOURCE_VALIDATION_RP_FILTER.to_string();
        let auto_row = source_validation_row(&auto);
        assert!(auto_row.starts_with("auto"), "{auto_row}");
        assert!(auto_row.contains("解析为 rp_filter"), "{auto_row}");
        // When the two words agree there is nothing to explain, so no arrow.
        assert!(!source_validation_row(&plan).contains("解析为"));
        // `auto` with no ingress resolves to off, and that is a supported
        // configuration — not the half-configured gap `rp_filter` produces.
        auto.source_validation_resolved = SOURCE_VALIDATION_OFF.to_string();
        auto.wan_interfaces.clear();
        let auto_off = source_validation_row(&auto);
        assert!(auto_off.contains("解析为 off"), "{auto_off}");
        assert!(
            !auto_off.contains("具名缺口"),
            "auto resolving to off is not a gap: {auto_off}"
        );
        let mut gap = plan.clone();
        gap.wan_interfaces.clear();
        let gap_row = source_validation_row(&gap);
        assert!(gap_row.contains("未声明"), "{gap_row}");
        assert!(
            gap_row.contains("source_validation_unconfigured"),
            "{gap_row}"
        );
        assert!(gap_row.contains("start 会被拒绝"), "{gap_row}");
        // `off` is a policy, so its row names it rather than rendering nothing.
        let mut off = plan;
        off.source_validation = SOURCE_VALIDATION_OFF.to_string();
        off.source_validation_resolved = SOURCE_VALIDATION_OFF.to_string();
        off.wan_interfaces.clear();
        let off_row = source_validation_row(&off);
        // The row starts with the *policy word*, which is still `off` — the reason
        // kind is `source_validation_off`, but the configuration word is not.
        assert!(off_row.starts_with(SOURCE_VALIDATION_OFF), "{off_row}");
        assert!(
            !off_row.starts_with(SOURCE_VALIDATION_OFF_KIND),
            "{off_row}"
        );
        assert!(
            !off_row.contains("具名缺口"),
            "`off` with no ingress is not a gap: {off_row}"
        );
        // An unreported policy word is named, never an empty cell.
        off.source_validation = String::new();
        assert!(source_validation_row(&off).contains("未报告"));
    }

    #[test]
    fn the_default_profile_forwards_without_rewriting_and_is_not_read_as_no_nat() {
        // The default build's supported profile: `none` + `masquerade = false`.
        // Its nftables words are empty **by design**, so the branch decision must
        // come from `backend`, and the empty table/chain must not become a claim.
        let status = decode(NONE_FORWARD_ONLY);
        let plan = status.plan.clone().expect("a plan");
        let nat = status.nat.clone().expect("a NAT observation");
        assert_eq!(nat.backend, "none");
        assert_eq!(nat.available_backends, vec!["none".to_string()]);
        assert_eq!(nat.table, "");
        assert_eq!(nat.chain, "");
        assert_eq!(nat.rule, None);
        assert!(!nat.nft_available);
        // The state word is still the gateway's own, read verbatim.
        assert_eq!(lan_word(&nat.state), ("运行中", false));
        assert_eq!(
            nat_backend(&nat, Some(plan.masquerade)),
            NatBackend::NoneForwardOnly
        );
        // The note says what the empty words mean, and it says the supported
        // profile out loud instead of implying a capability gap.
        let note = nat_backend_note(NatBackend::NoneForwardOnly).expect("a note");
        assert!(note.contains("只转发"), "{note}");
        assert!(note.contains("不是「不支持 NAT」"), "{note}");
        assert!(note.contains("规则丢了"), "{note}");
        // An absent plan may not turn a forward-only slice into a refusal.
        assert_eq!(nat_backend(&nat, None), NatBackend::NoneForwardOnly);
    }

    #[test]
    fn a_default_build_asked_to_masquerade_is_a_named_refusal_not_a_broken_slice() {
        // `masquerade = true` on `none`: no compiled backend can rewrite, so the
        // gateway refuses `start` before opening the book and the state stays
        // 已停用. That is a configuration verdict, and the branch must say so.
        let status = decode(NONE_MASQUERADE_REFUSED);
        let plan = status.plan.clone().expect("a plan");
        let nat = status.nat.clone().expect("a NAT observation");
        assert_eq!(nat.backend, "none");
        assert!(plan.masquerade);
        assert_eq!(nat.state, LAN_STOPPED);
        assert!(nat.reason.starts_with("nat_unavailable"));
        assert_eq!(
            nat_backend(&nat, Some(plan.masquerade)),
            NatBackend::NoneMasqueradeRefused
        );
        let note = nat_backend_note(NatBackend::NoneMasqueradeRefused).expect("a note");
        assert!(note.contains("nat_unavailable"), "{note}");
        assert!(note.contains("lan.masquerade"), "{note}");
        // The two `none` branches are different facts, so they may not share copy.
        assert_ne!(
            NAT_NONE_FORWARD_ONLY_NOTE, NAT_NONE_MASQUERADE_NOTE,
            "a forward-only profile is not a refused masquerade request"
        );
    }

    #[test]
    fn a_backend_word_this_build_does_not_know_earns_no_invented_capability() {
        let mut nat = decode(RUNNING).nat.expect("a NAT observation");
        nat.backend = "ebpf".into();
        assert_eq!(nat_backend(&nat, Some(true)), NatBackend::Foreign);
        assert_eq!(nat_backend_note(NatBackend::Foreign), None);
        // The raw word is still shown, so the operator can search for it.
        assert_eq!(nat.backend, "ebpf");
        assert!(NAT_FOREIGN_BACKEND_NOTE.contains("不推断"));
        // `netfilter` and `none` are the only words this view branches on.
        nat.backend = "netfilter".into();
        assert_eq!(nat_backend(&nat, Some(true)), NatBackend::Netfilter);
    }

    #[test]
    fn the_build_available_backends_and_the_configured_backend_stay_two_facts() {
        let status = decode(RUNNING);
        let nat = status.nat.clone().expect("a NAT observation");
        assert_eq!(
            available_backends_text(&nat.available_backends),
            "none，netfilter"
        );
        // A default build's list is exactly one word; it is not "every backend".
        let forward_only = decode(NONE_FORWARD_ONLY).nat.expect("a NAT observation");
        assert_eq!(
            available_backends_text(&forward_only.available_backends),
            "none"
        );
        // An empty list is unknown, never an empty set rendered as falsy.
        assert!(available_backends_text(&[]).contains("未报告"));
        // The configured value is the plan's, and an absent one is named.
        let plan = status.plan.expect("a plan");
        assert_eq!(nat_backend_row(&plan), "netfilter");
        let mut bare = plan;
        bare.nat_backend = String::new();
        assert!(nat_backend_row(&bare).contains("未报告"));
    }

    #[test]
    fn the_nat_card_title_names_both_capabilities() {
        // "NAT" alone would make a forward-only profile read as a missing feature;
        // the card covers forwarding and rewriting, so the title says both.
        assert_eq!(NAT_CARD_TITLE, "NAT 与转发");
        assert!(NAT_CARD_TITLE.contains("转发"));
    }

    #[test]
    fn a_status_missing_a_counter_field_fails_closed() {
        // No invented zero: a partial counter set is a decoding failure, so the
        // view shows a named failure instead of "0 frames were handled".
        let partial = RUNNING.replace(r#""malformed": 0,"#, "");
        assert!(serde_json::from_str::<LanStatus>(&partial).is_err());
        let without_summary = RUNNING.replace(r#""quarantined": 0, "#, "");
        assert!(serde_json::from_str::<LanStatus>(&without_summary).is_err());
        let foreign: LanStatus = serde_json::from_str(
            &RUNNING.replace(r#""schema_version": 1"#, r#""schema_version": 2"#),
        )
        .unwrap();
        assert!(crate::api::require_schema(&foreign).is_err());
    }

    #[test]
    fn a_disabled_slice_decodes_without_plan_or_nat() {
        let text = r#"{"schema_version":1,"captured_at":"2026-12-10T08:00:00Z",
            "source_revision":"loimi-0.3.0","state":"已停用","reason":"lan_disabled",
            "plan":null,"nat":null,
            "dhcp":{"discover":0,"request":0,"decline":0,"release":0,"offers":0,
                    "acks":0,"naks":0,"other_server":0,"malformed":0,"lease_errors":0,
                    "quarantined":0,"silent":0},
            "dns":{"forwarded":0,"servfail":0,"rejected":0,"tcp_fallback":0,"timeout":0},
            "leases":{"capacity":0,"offered":0,"bound":0,"quarantined":0,"free":0},
            "restored":0}"#;
        let status = decode(text);
        assert!(status.plan.is_none() && status.nat.is_none());
        assert!(policy(false, &status.state).unconfigured);
    }

    #[test]
    fn the_config_and_lease_fixtures_decode_and_keep_privacy() {
        let config: LanConfig = serde_json::from_str(
            r#"{"schema_version":1,"captured_at":"2026-12-10T08:00:00Z",
                "source_revision":"loimi-0.3.0","enabled":true,"state":"configured",
                "plan":{"interface":"eth1","gateway":"10.14.0.1","prefixlen":24,
                        "lan_cidr":"10.14.0.0/24","pool_start":"10.14.0.100",
                        "pool_end":"10.14.0.120","pool_capacity":21,
                        "lease_seconds":600,"offer_seconds":60,
                        "dns_listen":"10.14.0.1:53","dns_upstreams":["192.0.2.53:53"],
                        "masquerade":true,"nat_backend":"netfilter",
                        "lease_path":"/var/lib/loimi/leases.toml",
                        "forwarding_state_path":"/run/loimi/forwarding-4026531833-14330.toml",
                        "source_validation":"rp_filter",
                        "source_validation_resolved":"rp_filter","wan_interfaces":["wan0"]}}"#,
        )
        .unwrap();
        assert!(config.enabled);
        assert_eq!(
            config.plan.clone().unwrap().lease_path,
            "/var/lib/loimi/leases.toml"
        );

        // Privacy: the projected lease carries `client`, and no raw `mac` field
        // may be read into the view even if a gateway started sending one.
        let leases: LanLeases = serde_json::from_str(
            r#"{"schema_version":1,"captured_at":"2026-12-10T08:00:00Z",
                "source_revision":"loimi-0.3.0","enabled":true,"opened":true,
                "summary":{"capacity":21,"offered":0,"bound":1,"quarantined":0,"free":20},
                "leases":[{"client":"hw:02:00:00:00:00:01","address":"10.14.0.100",
                           "state":"bound","hostname":null,"expires_at":1800000000,
                           "seconds_remaining":600}]}"#,
        )
        .unwrap();
        assert!(leases.opened);
        assert_eq!(leases.leases[0].client, "hw:02:00:00:00:00:01");
        assert_eq!(leases.leases[0].hostname, None);
        assert_eq!(crate::api::require_schema(&config), Ok(()));
        assert_eq!(crate::api::require_schema(&leases), Ok(()));
    }

    #[test]
    fn every_lifecycle_word_maps_to_itself_and_a_foreign_word_becomes_unknown() {
        assert_eq!(lan_word("运行中"), ("运行中", false));
        assert_eq!(lan_word("已停用"), ("已停用", false));
        assert_eq!(lan_word("需恢复"), ("需恢复", false));
        // Words from the L1 table that this slice never produces, and words from
        // nowhere, are both named as foreign instead of being adopted.
        for word in ["降级", "未知", "running", "", "已停用 "] {
            let (shown, foreign) = lan_word(word);
            assert_eq!(shown, LAN_UNKNOWN, "{word:?}");
            assert!(foreign, "{word:?}");
        }
    }

    #[test]
    fn a_running_slice_refuses_start_and_allows_stop() {
        let policy = policy(true, LAN_RUNNING);
        assert_eq!(policy.word, LAN_RUNNING);
        assert!(!policy.foreign);
        assert!(!policy.start.enabled);
        assert!(
            policy.start.reason.unwrap().contains("already_started"),
            "a refused start must name the gateway's own refusal kind"
        );
        assert!(policy.stop.enabled);
        assert!(policy.stop.reason.is_none());
        assert!(!policy.recovery);
        assert!(policy.recovery_note.is_none());
    }

    #[test]
    fn a_stopped_slice_allows_start_and_refuses_a_stop_that_would_do_nothing() {
        let policy = policy(true, LAN_STOPPED);
        assert_eq!(policy.word, LAN_STOPPED);
        assert!(policy.start.enabled);
        assert!(!policy.stop.enabled);
        assert!(policy.stop.reason.unwrap().contains("释放"));
        assert!(!policy.recovery);
    }

    #[test]
    fn a_recovery_slice_forbids_retry_and_keeps_only_the_release_action() {
        let policy = policy(true, LAN_RECOVERY);
        assert_eq!(policy.word, LAN_RECOVERY);
        assert!(policy.recovery);
        assert!(!policy.start.enabled);
        let reason = policy.start.reason.unwrap();
        assert!(reason.contains("重试"), "{reason}");
        assert!(reason.contains("需恢复"), "{reason}");
        assert!(policy.stop.enabled);
        let note = policy
            .recovery_note
            .expect("a recovery slice explains itself");
        assert!(note.contains("需恢复"), "{note}");
        assert!(note.contains("NAT"), "{note}");
        assert!(
            note.contains("不宣称"),
            "the note must not claim recovery: {note}"
        );
    }

    #[test]
    fn an_unconfigured_slice_offers_no_lifecycle_control() {
        let policy = policy(false, LAN_STOPPED);
        assert!(policy.unconfigured);
        assert!(!policy.start.enabled && !policy.stop.enabled);
        assert!(policy.start.reason.unwrap().contains("lan_disabled"));
        assert!(policy.stop.reason.is_some());
        assert!(!policy.recovery);
    }

    #[test]
    fn an_unreadable_state_disables_every_control_and_says_so() {
        let policy = policy(true, "封装中");
        assert_eq!(policy.word, LAN_UNKNOWN);
        assert!(policy.foreign);
        assert!(!policy.start.enabled && !policy.stop.enabled);
        assert!(policy.start.reason.unwrap().contains("未知"));
        assert!(policy.stop.reason.unwrap().contains("未知"));
    }

    #[test]
    fn the_initial_reason_is_explained_without_claiming_the_slice_is_unconfigured() {
        // `api::LAN_STOPPED_REASON_NOTE`: a configured-but-stopped slice reports
        // core's initial `lan_disabled`, so this word cannot prove "no [lan]".
        let note = reason_note("lan_disabled").expect("explained");
        assert!(note.contains("配置过但从未启动"), "{note}");
        assert!(note.contains("/api/v1/lan/config"), "{note}");
        assert!(
            !note.contains("配置里没有"),
            "the note must not decide configuration: {note}"
        );
    }

    #[test]
    fn known_reason_kinds_are_explained_and_unknown_ones_are_not() {
        assert!(reason_note("lan_running").unwrap().contains("运行"));
        assert!(
            reason_note("nat_drift: nat_table_absent")
                .unwrap()
                .contains("漂移")
        );
        assert!(
            reason_note("bind_failed_and_nat_cleanup_failed: bind failed; nft failed")
                .unwrap()
                .contains("NAT")
        );
        assert!(reason_note("lan_stop_incomplete: unbind=ok nat=timeout").is_some());
        assert!(reason_note("lan_pool_exhausted: 21 of 21 addresses are leased").is_some());
        // No explanation exists for a kind this client has never seen; the raw
        // reason is still shown, and nothing is invented.
        assert_eq!(reason_note("lan_frobnicate"), None);
        assert_eq!(reason_note(""), None);
    }

    #[test]
    fn the_residual_kinds_carry_their_own_explanation() {
        // Two distinct facts, two notes: `nat_residual` is residue this slice may
        // release and `nat_residual_locked` is residue it cannot prove is its own.
        // The pre-state record lives in the namespace file, so its faults are the
        // `forwarding_*` kinds pinned by the next two tests.
        let residual = reason_note("nat_residual: nat_owned_table_present; last=lan_stopping")
            .expect("explained");
        assert!(residual.contains("残留"), "{residual}");
        assert!(residual.contains("需恢复"), "{residual}");
        assert!(
            residual.contains("last="),
            "the note must account for the stored suffix it does not vouch for: {residual}"
        );
        // `nat_residual` has two sources, and a note that named only the table
        // would describe the one shape where the table read sees nothing as "our
        // table is still there". Both observations are named, and the reason
        // after the colon is what tells them apart.
        for source in [
            "nat_owned_table_present",
            "forwarding_restore_pending",
            ".forwarding",
            "ip_forward",
            "0/1",
        ] {
            assert!(
                residual.contains(source),
                "the note must name the {source} source it covers: {residual}"
            );
        }
        assert!(
            residual.contains("表可能已经不在"),
            "the baseline source is exactly the case with no table left: {residual}"
        );
        // Three debts can be owed at once — the table read, the forwarding record
        // and the reverse-path record — and then the colon quotes whichever
        // `status` answers first. The note may not read as if only one branch could
        // produce it, and it must name the third source so `source_validation_pending`
        // is not mistaken for the forwarding debt under another name.
        assert!(
            residual.contains("三者可能同时成立"),
            "all three debts can be owed together: {residual}"
        );
        assert!(
            residual.contains("source_validation_pending") && residual.contains("rp_filter"),
            "the reverse-path debt is its own source, named where the operator meets it: {residual}"
        );
        assert!(
            residual.contains("报错一个 sysctl"),
            "folding the two records into one word would name the wrong sysctl: {residual}"
        );
        // The first source is not "an owned table" only: a table without our chain
        // also lands here, and it belongs to someone else. Calling every table in
        // this branch ours would invite the operator to delete a live gateway's.
        assert!(
            residual.contains("他人所有") && residual.contains("不能当自己的删"),
            "a foreign table is in this branch too and is not ours to delete: {residual}"
        );
        // `last=` is the *stored* reason, not this observation's: the note may not
        // present the suffix as part of what the read just saw.
        assert!(
            residual.contains("旧原因") && residual.contains("本轮观测"),
            "the note must say which half of the reason is this observation: {residual}"
        );
        // Neither source replaces the other, and needs-recovery is not recovery.
        assert!(
            residual.contains("不代表已恢复"),
            "the note may not read as a completed restore: {residual}"
        );
        let locked = reason_note("nat_residual_locked: lan_already_running: <lease>.lock is held")
            .expect("explained");
        assert!(locked.contains("租约锁"), "{locked}");
        assert!(locked.contains("零改动"), "{locked}");
        assert!(
            locked.contains("nft"),
            "the note must say which mutations did not happen: {locked}"
        );
        assert_ne!(
            residual, locked,
            "one note for two causes would mislabel one of them"
        );
        // The pre-global per-slice kind is **gone**: the record is now one per
        // namespace, and its failures are the six `forwarding_*` kinds. A note for
        // a kind the gateway stopped emitting would be an invented cause.
        assert_eq!(reason_note("forwarding_baseline"), None);
        assert_eq!(
            reason_note("forwarding_baseline_clear=forwarding_state"),
            None
        );
    }

    #[test]
    fn the_namespace_record_kinds_are_explained_and_kept_apart() {
        // Six kinds, six notes. They are the record's own vocabulary
        // (`crates/loimi-core/src/lan/forwarding.rs`), not the table's, and a slice
        // that owns no nftables object at all still meets every one of them.
        let kinds = [
            "forwarding_foreign",
            "forwarding_legacy_baseline",
            "forwarding_state_unreadable",
            "forwarding_unreadable",
            "forwarding_write",
            "forwarding_readback",
        ];
        let mut notes = Vec::new();
        for kind in kinds {
            let note = reason_note(kind).unwrap_or_else(|| panic!("{kind} is unexplained"));
            assert!(!note.is_empty(), "{kind}");
            notes.push(note);
        }
        let unique: std::collections::BTreeSet<&str> = notes.iter().copied().collect();
        assert_eq!(unique.len(), kinds.len(), "two record kinds share one note");
        // The foreign record is the collision the record exists to expose: the note
        // may not offer to adopt, overwrite or restore another slice's pre-state,
        // and it must say what happened (zero writes).
        let foreign = reason_note(
            "forwarding_foreign: /run/loimi/forwarding.toml is owned by lease 0123 (baseline 0)",
        )
        .expect("explained");
        for phrase in ["属于别的切片", "零 sysctl 写", "不接管", "owner"] {
            assert!(foreign.contains(phrase), "{phrase}: {foreign}");
        }
        assert!(
            foreign.contains("lan.forwarding_state_path"),
            "the note names the record, not the lease book: {foreign}"
        );
        // The pre-global file is refused by name and is still readable evidence.
        let legacy = reason_note("forwarding_legacy_baseline").expect("explained");
        assert!(legacy.contains(".forwarding"), "{legacy}");
        assert!(legacy.contains("拒绝"), "{legacy}");
        assert!(
            legacy.contains("删除"),
            "the operator's next step is to delete it: {legacy}"
        );
        // An unreadable record is a debt, never an absence: "cannot read" is not
        // "nothing is recorded", and guessing 0 would disable forwarding another
        // tool enabled.
        let unreadable =
            reason_note("forwarding_state_unreadable: forwarding_state: ...").expect("explained");
        assert!(unreadable.contains("需恢复"), "{unreadable}");
        assert!(unreadable.contains("没有记录"), "{unreadable}");
        assert!(unreadable.contains("不猜"), "{unreadable}");
        // The sysctl read failure is the one whose colon carries a read error.
        let sysctl =
            reason_note("forwarding_unreadable: forwarding_readback: ...").expect("explained");
        assert!(sysctl.contains("ip_forward"), "{sysctl}");
        assert!(sysctl.contains("需恢复"), "{sysctl}");
        // `forwarding_write` and `forwarding_readback` are distinct: a failed write
        // and a readback that disagreed are two different debts.
        assert_ne!(
            reason_note("forwarding_write"),
            reason_note("forwarding_readback")
        );
    }

    #[test]
    fn the_namespace_words_are_explained_apart_from_the_cross_slice_ones() {
        // B7 added four words, and they are two *pairs*, not two words with
        // synonyms. `forwarding_foreign` / `source_validation_foreign` mean another
        // slice in **this** namespace: its holder can be found and stopped.
        // `forwarding_foreign_namespace` / `source_validation_foreign_namespace` mean
        // a record that names another namespace (or another boot): no holder here can
        // help, and only the *path* can be fixed. Collapsing either pair would send
        // the operator to a remedy that cannot work.
        for kind in [
            "forwarding_foreign_namespace",
            "source_validation_foreign_namespace",
            "forwarding_state_no_namespace",
            "source_validation_state_no_namespace",
        ] {
            let note = reason_note(kind).unwrap_or_else(|| panic!("{kind} is unexplained"));
            assert!(!note.is_empty(), "{kind}");
            assert!(
                note.contains("零 sysctl 写"),
                "every one of the four refuses with zero writes: {kind}: {note}"
            );
        }
        let foreign = reason_note("forwarding_foreign").expect("explained");
        let namespace = reason_note("forwarding_foreign_namespace").expect("explained");
        assert_ne!(foreign, namespace, "two remedies may not share one note");
        assert_ne!(
            reason_note("source_validation_foreign"),
            reason_note("source_validation_foreign_namespace"),
            "the reverse-path pair is two remedies for the same reason"
        );
        // The namespace word has to say *which* namespace — the record carries the
        // identity precisely so a reader can compare it — and it has to name the one
        // field whose value fixes the collision.
        assert!(
            namespace.contains("netns_id") && namespace.contains("boot_id"),
            "a namespace refusal that does not name the identity is unactionable: {namespace}"
        );
        assert!(
            namespace.contains("lan.forwarding_state_path"),
            "the fix is the path, so the note names the key that sets it: {namespace}"
        );
        assert!(
            namespace.contains("`/run` 并不隔离"),
            "the cause is that /run is not namespaced: {namespace}"
        );
        assert!(
            namespace.contains("绝不接管或删除"),
            "another namespace's record is evidence, not this slice's to delete: {namespace}"
        );
        // The no-namespace word is neither of the other two: not "unreadable" and not
        // "someone else's". Its next step is the file's deletion.
        let no_namespace = reason_note("forwarding_state_no_namespace").expect("explained");
        assert!(
            no_namespace.contains("没有任何命名空间能证明"),
            "the fact is that no namespace can claim it, not that a read failed: {no_namespace}"
        );
        assert!(no_namespace.contains("删除"), "{no_namespace}");
        assert_ne!(
            Some(no_namespace),
            reason_note("forwarding_state_unreadable"),
            "an absent identity is not an unreadable record"
        );
        assert_ne!(no_namespace, foreign);
        assert_ne!(
            Some(no_namespace),
            reason_note("forwarding_foreign_namespace"),
            "an absent identity and a mismatched one are two facts"
        );
        // Every one of the four reports 需恢复 rather than 已停用, and none of them
        // may read as a completed restore.
        for kind in [
            "forwarding_foreign_namespace",
            "source_validation_foreign_namespace",
            "forwarding_state_no_namespace",
            "source_validation_state_no_namespace",
        ] {
            let note = reason_note(kind).expect("explained");
            assert!(note.contains("需恢复"), "{kind}: {note}");
            assert!(
                note.contains("不代表已恢复") || note.contains("不读成已还原"),
                "{kind}: {note}"
            );
        }
    }

    #[test]
    fn a_reason_nested_in_another_reason_is_explained_by_its_own_word() {
        // A namespace-less record is a codec-level failure, so core reports it
        // through the record's generic read failure and the specific word is nested
        // inside that message. The envelope's note alone would say "could not be
        // read" for the one case whose next step is exact.
        let nested = nested_reason_note(
            "forwarding_state_unreadable: forwarding_state: /run/loimi/forwarding-4026531833.toml: \
             forwarding_state_no_namespace: the record carries no network-namespace identity",
        )
        .expect("the nested word is explained");
        assert_eq!(nested.0, "forwarding_state_no_namespace");
        assert_eq!(Some(nested.1), reason_note("forwarding_state_no_namespace"));
        // The same one level deeper: `nat_residual` pastes the observation's reason
        // into its own text, and this view explains the innermost named kind.
        let residual = nested_reason_note(
            "nat_residual: forwarding_state_unreadable: forwarding_state: <path>: \
             forwarding_state_no_namespace: the record carries no identity; last=lan_stopping",
        )
        .expect("the nested word is explained through the residue envelope");
        assert_eq!(residual.0, "forwarding_state_no_namespace");
        assert_eq!(
            nested_reason_note("nat_residual: forwarding_state_unreadable: <path>:                                 source_validation_state_no_namespace: no identity")
                .expect("explained")
                .0,
            "source_validation_state_no_namespace",
            "the reverse-path word resolves too, and to itself"
        );
        // `last=` is the *stored* reason: a previous observation's fact, so a kind
        // named only after it is not this read's to gloss.
        assert_eq!(
            nested_reason_note(
                "nat_residual: nat_owned_table_present; last=nat_drift: nat_table_absent"
            ),
            None,
            "the stored reason is not part of this observation"
        );
        // A message that nests nothing explained has no nested note: the outer note
        // already stands on its own, and a second paragraph would duplicate it.
        assert_eq!(
            nested_reason_note(
                "forwarding_state_unreadable: forwarding_state: <path>: is not a valid record"
            ),
            None
        );
        assert_eq!(nested_reason_note("lan_running"), None);
        assert_eq!(nested_reason_note(""), None);
        // A longer kind never inherits a shorter one's note, in either direction.
        assert_eq!(
            nested_reason_note("nat_residual: forwarding_state: <path>: xforwarding_foreign: no"),
            None,
            "a kind must start a token, not ride inside a longer word"
        );
    }

    #[test]
    fn the_four_forwarding_words_of_the_default_profile_are_explained_apart() {
        // One `ip_forward` read plus this instance's own `apply` claim produce
        // four words, and each is a different fact. Two of them (`owned` /
        // `enabled_elsewhere`) share the sysctl value `1` and differ only in
        // whether *this* instance applied, and two share the word `已停用` and
        // differ only in the sysctl; one note for all four would have to hedge,
        // which is exactly the conflation the words exist to prevent.
        let owned = reason_note("nat_forwarding_owned").expect("explained");
        let drift = reason_note("nat_forwarding_drift").expect("explained");
        let elsewhere = reason_note("nat_forwarding_enabled_elsewhere").expect("explained");
        let disabled = reason_note("nat_forwarding_disabled").expect("explained");
        // Four facts, four notes: no pair may collapse into one sentence.
        assert_ne!(owned, drift);
        assert_ne!(owned, elsewhere);
        assert_ne!(owned, disabled);
        assert_ne!(drift, elsewhere);
        assert_ne!(drift, disabled);
        assert_ne!(
            elsewhere, disabled,
            "`1` that is someone else's is not `0` that is nobody's"
        );
        // Each note names the sysctl it is about, and that ownership is a separate
        // input: `ip_forward` is machine-global, so `1` never means "ours".
        for (kind, note) in [
            ("owned", owned),
            ("drift", drift),
            ("enabled_elsewhere", elsewhere),
            ("disabled", disabled),
        ] {
            assert!(
                note.contains("ip_forward"),
                "the {kind} note must name the sysctl it reads: {note}"
            );
        }
        assert!(
            owned.contains("owned 仍为 false") && owned.contains("机器全局"),
            "a `1` observed by this process does not prove this process wrote it: {owned}"
        );
        // The two words that coincide with `已停用`: the one where the switch is
        // someone else's must say the gateway will not turn it off, and the one
        // where it is off must say the slice is clean rather than broken.
        assert!(
            elsewhere.contains("已停用") && elsewhere.contains("不归本实例"),
            "`enabled_elsewhere` is the stopped word with a foreign `1`: {elsewhere}"
        );
        assert!(
            elsewhere.contains("lan.forwarding_state_path")
                && elsewhere.contains("forwarding-<inode>-<cookie>.toml")
                && elsewhere.contains("一个字节也不写"),
            "restoring forwarding is the namespace record's job, not this view's: {elsewhere}"
        );
        assert!(
            !elsewhere.contains("<lease_path>.forwarding"),
            "the per-slice baseline is the pre-global shape this build refuses: {elsewhere}"
        );
        assert!(
            disabled.contains("已停用") && disabled.contains("干净状态"),
            "the off switch with no debt is the clean default, not a failure: {disabled}"
        );
        // Drift is the one of the four that is recovery, and recovery is a debt.
        assert!(
            drift.contains("需恢复"),
            "an apply that is no longer provable is recovery, not stopped: {drift}"
        );
        assert!(
            drift.contains("不代表已恢复") && drift.contains("重试"),
            "需恢复 may not read as a completed restore or as a retry that will work: {drift}"
        );
        assert!(
            !owned.contains("需恢复"),
            "the owned word is the running shape; it may not also claim recovery: {owned}"
        );
        // The one of the four that carries the *running* word must not let the
        // switch be read as rewriting: the default backend owns no table at all.
        // The three non-running notes need no such clause — `已停用`/`需恢复`
        // already claim nothing about masquerade.
        assert!(
            owned.contains("不改写"),
            "`运行中` plus a `1` is forwarding only, never masquerading: {owned}"
        );
    }

    #[test]
    fn a_reason_that_only_starts_with_a_known_kind_is_not_explained_by_it() {
        // The lookup matches a kind boundary, not a substring: a longer or
        // differently written kind must not inherit a note it does not describe.
        assert_eq!(reason_note("nat_residuals"), None);
        assert_eq!(reason_note("nat_residual-locked"), None);
        assert_eq!(
            reason_note("forwarding_baseline_clear=forwarding_baseline"),
            None
        );
        assert_eq!(reason_note("lan_running_late"), None);
        // The two separation forms the gateway actually emits do resolve.
        assert!(reason_note("nat_residual: x").is_some());
        assert!(reason_note("nat_residual x").is_some());
    }

    #[test]
    fn every_lifecycle_word_has_its_own_shape_and_belongs_to_l1() {
        let shapes: Vec<&str> = LAN_STATES
            .iter()
            .map(|word| state_shape(word, false))
            .collect();
        assert_eq!(shapes, vec!["running", "not-started", "recovery"]);
        let mut unique = shapes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 3, "two words must not share a shape");
        for word in LAN_STATES {
            assert!(crate::api::valid_l1(word), "{word}");
        }
        // A foreign word gets the unknown shape, not a status colour.
        assert_eq!(state_shape("运行中", true), "unknown");
        assert_eq!(state_shape("封装中", false), "unknown");
    }

    #[test]
    fn lease_states_are_labelled_as_lease_facts_not_as_l1_words() {
        assert_eq!(lease_state_label("bound"), ("已绑定", false));
        assert_eq!(lease_state_label("offered"), ("已 Offer，未 ACK", false));
        assert_eq!(
            lease_state_label("quarantined"),
            ("隔离中（DECLINE）", false)
        );
        // No lease state is ever shown as an L1 judgement word.
        for state in ["bound", "offered", "quarantined"] {
            let (label, foreign) = lease_state_label(state);
            assert!(!foreign);
            assert!(
                !LAN_STATES.contains(&label),
                "{label} must not be an L1 word"
            );
        }
        // A state this client has not seen is named, not guessed.
        assert_eq!(lease_state_label("reserved"), (LAN_UNKNOWN, true));
        assert_eq!(lease_state_label(""), (LAN_UNKNOWN, true));
    }

    #[test]
    fn leases_are_ordered_by_address_then_client_key() {
        let lease = |address: &str, client: &str, expires_at: u64, seconds: u64| Lease {
            client: client.to_string(),
            address: address.to_string(),
            state: "bound".to_string(),
            hostname: None,
            expires_at,
            seconds_remaining: seconds,
        };
        let ordered = ordered_leases(&[
            lease("10.14.0.110", "hw:02:00:00:00:00:02", 1_800_000_000, 600),
            lease("10.14.0.100", "hw:02:00:00:00:00:03", 1_800_000_100, 700),
            lease("10.14.0.100", "hw:02:00:00:00:00:01", 1_800_000_050, 550),
        ]);
        assert_eq!(ordered[0].client, "hw:02:00:00:00:00:01");
        assert_eq!(ordered[1].client, "hw:02:00:00:00:00:03");
        assert_eq!(ordered[2].address, "10.14.0.110");
    }

    #[test]
    fn the_plan_projection_names_configuration_not_observations() {
        let plan = decode(RUNNING).plan.expect("a plan");
        let rows = plan_rows(&plan);
        // 13 pre-existing rows, plus the backend dimension, plus the namespace's
        // forwarding record, plus the source-validation policy.
        assert_eq!(rows.len(), 16);
        let find = |label: &str| {
            rows.iter()
                .find(|(name, _)| *name == label)
                .unwrap_or_else(|| panic!("{label} missing"))
                .1
                .clone()
        };
        assert_eq!(find("interface（LAN 侧接口）"), "eth1");
        assert_eq!(find("lan_cidr"), "10.14.0.0/24");
        assert_eq!(find("pool_capacity（地址数）"), "21");
        assert_eq!(find("dns_upstreams（仅 LAN 客户端）"), "192.0.2.53:53");
        assert!(find("masquerade（是否要求地址改写）").contains("已声明"));
        // `masquerade` is a *declaration*: the rewriting itself is the backend's.
        // The label and the value both say so, because "已声明" alone read as "the
        // table exists" and that is the one claim a config projection cannot make.
        let masquerade_label = rows
            .iter()
            .find(|(label, _)| label.contains("masquerade"))
            .map(|(label, _)| *label)
            .expect("the masquerade row");
        assert_eq!(masquerade_label, "masquerade（是否要求地址改写）");
        assert!(find(masquerade_label).contains("由 nat_backend 决定"));
        assert_eq!(find("nat_backend（配置的后端）"), "netfilter");
        assert!(find("lease_path（配置文件所有，只读）").contains("leases.toml"));
        // The forwarding record is the *namespace's*, and its row says so: one
        // `ip_forward` per namespace means one record, not one per lease file.
        assert_eq!(
            find("forwarding_state_path（命名空间转发记录，配置文件所有）"),
            "/run/loimi/forwarding-4026531833-14330.toml"
        );
        // An empty upstream list is stated as undeclared, never as "no upstream".
        let mut bare = plan.clone();
        bare.dns_upstreams.clear();
        let bare_rows = plan_rows(&bare);
        assert!(
            bare_rows
                .iter()
                .any(|(label, value)| *label == "dns_upstreams（仅 LAN 客户端）"
                    && value.starts_with("—（未声明）"))
        );
        // A plan without masquerade names the consequence, not just false.
        let mut plain = plan.clone();
        plain.masquerade = false;
        let plain_rows = plan_rows(&plain);
        assert!(
            plain_rows
                .iter()
                .any(|(label, value)| label.contains("masquerade") && value.contains("不建立"))
        );
        // The default profile's backend is its own row, and the default build's
        // refusals stay visible there rather than in the masquerade row.
        let mut none = plan;
        none.nat_backend = "none".to_string();
        none.masquerade = false;
        let none_rows = plan_rows(&none);
        assert!(
            none_rows
                .iter()
                .any(|(label, value)| *label == "nat_backend（配置的后端）" && value == "none")
        );
    }

    #[test]
    fn counter_rows_are_named_in_a_fixed_order_and_preserve_zeros() {
        let status = decode(RUNNING);
        let dhcp = dhcp_rows(&status.dhcp);
        assert_eq!(dhcp.len(), 12);
        assert_eq!(dhcp[0], ("discover", "DISCOVER", 3));
        assert_eq!(dhcp[5], ("acks", "ACK", 2));
        assert_eq!(dhcp[8], ("malformed", "畸形帧", 0));
        assert_eq!(dhcp[9], ("lease_errors", "租约错误", 0));
        // `quarantined` is the eleventh row and its own fact: the fixture moves it,
        // so a row that printed a zero, or the `naks`/`lease_errors` value, fails.
        assert_eq!(dhcp[10], ("quarantined", "隔离丢弃（DISCOVER）", 1));
        // `silent` is the twelfth and its own fact: the fixture moves it apart from
        // both `naks` and `malformed`, so a row that folded it into either fails.
        assert_eq!(dhcp[11], ("silent", "静默不回应（REQUEST）", 2));
        let dns = dns_rows(&status.dns);
        assert_eq!(dns.len(), 5);
        assert_eq!(dns[0], ("forwarded", "已转发", 5));
        assert_eq!(dns[1], ("servfail", "SERVFAIL", 1));
        assert_eq!(dns[3], ("tcp_fallback", "TCP 回退", 0));
    }

    #[test]
    fn the_quarantine_counter_is_its_own_row_and_not_a_lease_error() {
        // The core design says the three counts are mutually exclusive:
        // `quarantined` counts a dropped DISCOVER, `naks` a quarantined REQUEST,
        // and neither is a `lease_error` (isolation is an operator policy, not a
        // lease fault). A view that folded them together would hide the policy the
        // operator set, so each value is moved independently here.
        let mut counters = decode(RUNNING).dhcp;
        assert_eq!(dhcp_rows(&counters)[10].2, 1);
        let quarantined_before = dhcp_rows(&counters)[10].2;
        counters.quarantined = 7;
        counters.naks = 7;
        counters.lease_errors = 7;
        let rows = dhcp_rows(&counters);
        assert_eq!(rows[10], ("quarantined", "隔离丢弃（DISCOVER）", 7));
        assert_eq!(rows[6], ("naks", "NAK", 7));
        assert_eq!(rows[9], ("lease_errors", "租约错误", 7));
        assert_ne!(quarantined_before, rows[10].2);
        // Every wire name is unique, so one counter cannot shadow another.
        let mut wires: Vec<&str> = rows.iter().map(|(wire, _, _)| *wire).collect();
        let count = wires.len();
        wires.sort_unstable();
        wires.dedup();
        assert_eq!(wires.len(), count);
        // Every core counter must have a row: `tests/webui/test_webui.py` pins this
        // wire-name set against `crates/loimi-core/src/lan/dhcp.rs`, so a counter
        // the gateway adds cannot reach the screen as a missing row.
        assert_eq!(
            rows.iter().map(|(wire, _, _)| *wire).collect::<Vec<_>>(),
            vec![
                "discover",
                "request",
                "decline",
                "release",
                "offers",
                "acks",
                "naks",
                "other_server",
                "malformed",
                "lease_errors",
                "quarantined",
                "silent",
            ]
        );
    }

    #[test]
    fn a_silent_request_is_its_own_row_and_neither_a_nak_nor_a_malformed_frame() {
        // RFC 2131 §4.3.2 makes silence a **MUST** for an unknown INIT-REBOOT
        // client; RFC 1542 §1.2 says such a discard SHOULD still be counted. The
        // three counts answer different questions — `naks` means the client was
        // told, `malformed` means the server faulted, `silent` means this server
        // had nothing to say — so a view that folded them would report a rejection
        // the client never received. Each value is moved independently here.
        let mut counters = decode(RUNNING).dhcp;
        assert_eq!(dhcp_rows(&counters)[11].2, 2);
        let silent_before = dhcp_rows(&counters)[11].2;
        // Three different values, so a row that read the wrong field cannot pass by
        // agreeing with its neighbour.
        counters.silent = 9;
        counters.naks = 4;
        counters.malformed = 6;
        let rows = dhcp_rows(&counters);
        assert_eq!(rows[11], ("silent", "静默不回应（REQUEST）", 9));
        assert_eq!(rows[6], ("naks", "NAK", 4));
        assert_eq!(rows[8], ("malformed", "畸形帧", 6));
        assert_ne!(silent_before, rows[11].2);
        // Silence moved alone leaves its neighbours where they were: the row reads
        // `counters.silent`, not an alias of another counter.
        let mut alone = decode(RUNNING).dhcp;
        let acks_before = dhcp_rows(&alone)[5].2;
        alone.silent = 5;
        let alone_rows = dhcp_rows(&alone);
        assert_eq!(alone_rows[11].2, 5);
        assert_eq!(alone_rows[6], ("naks", "NAK", 0));
        assert_eq!(alone_rows[8], ("malformed", "畸形帧", 0));
        assert_eq!(alone_rows[5].2, acks_before, "silence is not an ACK either");
        // A zero is a real observation here too: no frame was silently dropped.
        let mut quiet = decode(RUNNING).dhcp;
        quiet.silent = 0;
        assert_eq!(
            dhcp_rows(&quiet)[11],
            ("silent", "静默不回应（REQUEST）", 0)
        );
    }

    #[test]
    fn a_counter_this_client_does_not_know_fails_closed() {
        // An unknown counter is a wire shape this view has not been taught: it must
        // fail closed like any other missing field rather than render 11 of 12
        // numbers and let the operator believe the missing one was zero. `quarantined`
        // first and now `silent` are the fields this test was written for, so both
        // are under test: each is a required, non-defaulted counter.
        let without = RUNNING.replace(r#", "quarantined": 1"#, "");
        assert!(serde_json::from_str::<LanStatus>(&without).is_err());
        // A row that a partial decode could still produce would be worse: the
        // summary path already fails closed, so the same is pinned here.
        let renamed = RUNNING.replace(r#""quarantined": 1"#, r#""quarantine": 1"#);
        assert!(serde_json::from_str::<LanStatus>(&renamed).is_err());
        // `silent` is now the field this property matters most for: it records a
        // protocol **MUST** (RFC 2131 §4.3.2), so a view that defaulted it would
        // present "this server answered nobody silently" as an observation. It is
        // required like every neighbour, and a status that omits it is a failure.
        let without_silent = RUNNING.replace(r#", "silent": 2"#, "");
        assert!(serde_json::from_str::<LanStatus>(&without_silent).is_err());
        let renamed_silent = RUNNING.replace(r#""silent": 2"#, r#""silence": 2"#);
        assert!(serde_json::from_str::<LanStatus>(&renamed_silent).is_err());
    }

    #[test]
    fn the_restored_count_is_a_lifecycle_fact_the_view_must_present() {
        // `restored` is the one number that says a restart kept leases alive. It is
        // a required wire field, so a partial status is a decoding failure and the
        // view never invents a zero; when it is present, the view has to show it.
        assert_eq!(decode(RUNNING).restored, 1);
        let without = RUNNING.replace("\"restored\": 1", "\"restored\": 0");
        assert_eq!(decode(&without).restored, 0);
        // The label names what the number counts, so 0 is "nothing was restored"
        // and not "no lease book" — `opened` is the field that answers that.
        let row = "restored（最近一次启动从租约账本恢复的租约数）";
        assert!(row.contains("恢复"));
    }

    #[test]
    fn a_refused_control_labels_itself_unavailable_rather_than_offering_itself() {
        // A disabled button whose name still reads "停止 LAN" is announced as an
        // offered action; the label carries the same verdict as the reason.
        assert_eq!(control_label("停止 LAN", true), "停止 LAN");
        assert_eq!(control_label("停止 LAN", false), "停止 LAN（不可用）");
        assert!(!control_label("启动 LAN", false).is_empty());
        for state in ["运行中", "已停用", "需恢复"] {
            let policy = policy(true, state);
            assert_eq!(
                control_label("启动 LAN", policy.start.enabled).contains("不可用"),
                !policy.start.enabled,
                "{state}"
            );
            assert_eq!(
                control_label("停止 LAN", policy.stop.enabled).contains("不可用"),
                !policy.stop.enabled,
                "{state}"
            );
        }
    }

    #[test]
    fn a_control_reason_and_its_label_never_disagree_about_availability() {
        // The paragraph bound by `aria-describedby` and the visible label are two
        // readings of one verdict. A refused control must say so in the paragraph;
        // an allowed one must not be labelled unavailable by either channel.
        for (enabled, label, reason) in [
            (true, "停止 LAN", policy(true, LAN_RUNNING)),
            (false, "启动 LAN", policy(true, LAN_RUNNING)),
            (false, "启动 LAN", policy(true, LAN_RECOVERY)),
            (true, "停止 LAN", policy(true, LAN_RECOVERY)),
            (true, "启动 LAN", policy(true, LAN_STOPPED)),
            (false, "停止 LAN", policy(true, LAN_STOPPED)),
            (false, "启动 LAN", policy(false, LAN_STOPPED)),
            (false, "停止 LAN", policy(true, "封装中")),
        ] {
            let control = if label.starts_with("启动") {
                &reason.start
            } else {
                &reason.stop
            };
            assert_eq!(control.enabled, enabled, "{label} in {}", reason.word);
            let text = control_reason(control, START_AVAILABLE, false, LAN_CLI_STATUS);
            assert!(!text.is_empty(), "{label} in {} has no reason", reason.word);
            if !enabled {
                assert!(
                    control_label(label, false).contains("不可用"),
                    "{label} in {} keeps an offering label",
                    reason.word
                );
            }
        }
    }

    #[test]
    fn the_band_refusal_names_both_causes_instead_of_hiding_the_gateways() {
        // A refused control under `<1024` is refused twice: the gateway would refuse
        // it, and this viewport refuses it as well. Overwriting the gateway's reason
        // with the width rule would hide why the control was disabled at 1440 too.
        let running = policy(true, LAN_RUNNING);
        let text = control_reason(&running.start, START_AVAILABLE, true, LAN_CLI_STOP);
        assert!(text.contains("<1024"), "{text}");
        assert!(text.contains("already_started"), "{text}");
        assert!(
            text.contains("lan stop"),
            "the band names a legal verb: {text}"
        );

        // Allowed by the policy, withheld by the band: still no offered-action label,
        // and the gateway's own caveat survives.
        let recovery = policy(true, LAN_RECOVERY);
        let caveat = control_reason(&recovery.stop, STOP_AVAILABLE, true, LAN_CLI_STOP);
        assert!(caveat.contains("<1024"), "{caveat}");
        assert!(caveat.contains("需恢复"), "{caveat}");
        assert!(caveat.contains("lan_stop_incomplete"), "{caveat}");

        // At 1440 the same control reads as available, with the caveat only.
        let wide = control_reason(&recovery.stop, STOP_AVAILABLE, false, LAN_CLI_STATUS);
        assert!(!wide.contains("<1024"), "{wide}");
        assert!(wide.contains("需恢复"), "{wide}");
    }

    #[test]
    fn a_control_with_no_named_reason_says_so_rather_than_showing_nothing() {
        let bare = Control {
            enabled: false,
            reason: None,
        };
        assert!(
            control_reason(&bare, START_AVAILABLE, false, LAN_CLI_STATUS)
                .contains("没有该控件的具名原因")
        );
        let available = Control {
            enabled: true,
            reason: None,
        };
        assert_eq!(
            control_reason(&available, START_AVAILABLE, false, LAN_CLI_STATUS),
            START_AVAILABLE
        );
        assert_eq!(
            control_reason(&available, STOP_AVAILABLE, false, LAN_CLI_STATUS),
            STOP_AVAILABLE
        );
    }

    #[test]
    fn the_below_1024_cli_alternative_is_derived_from_the_same_policy() {
        // The band may only name a verb the gateway would accept for this state: the
        // hardcoded `start` it used to print was the "retry" path the design forbids
        // in 需恢复, and a no-op stop for 已停用.
        assert_eq!(cli_alternative(&policy(true, LAN_RUNNING)), LAN_CLI_STOP);
        assert_eq!(cli_alternative(&policy(true, LAN_RECOVERY)), LAN_CLI_STOP);
        assert_eq!(cli_alternative(&policy(true, LAN_STOPPED)), LAN_CLI_START);
        // No lifecycle at all: neither verb would be accepted, so read instead.
        assert_eq!(cli_alternative(&policy(false, LAN_STOPPED)), LAN_CLI_STATUS);
        assert_eq!(cli_alternative(&policy(true, "封装中")), LAN_CLI_STATUS);
        // The recovery slice is the case that motivated the derivation: `start` is
        // refused by name there, so the band must never print it.
        let recovery = policy(true, LAN_RECOVERY);
        assert!(!recovery.start.enabled);
        assert!(!cli_alternative(&recovery).contains("start"));
        // Every alternative is a command the CLI actually publishes.
        for command in [LAN_CLI_START, LAN_CLI_STOP, LAN_CLI_STATUS] {
            assert!(command.starts_with("loimi lan "), "{command}");
            assert!(command.ends_with("--config loimi.toml"), "{command}");
        }
    }

    #[test]
    fn the_below_1024_band_never_claims_a_page_it_is_not_rendering() {
        // Under the unknown-outcome lock this band sits beside a control that
        // *is* usable at every width — the status read, which is the only exit
        // from an unanswered call. A headline that said "this view offers no
        // lifecycle operation / no usable button" would then be describing a
        // different page: the operator would be told nothing is pressable while
        // the one thing they must press is right above it.
        let open = band_headline(false);
        let locked = band_headline(true);
        assert_ne!(open, locked, "one sentence cannot serve both states");
        assert!(open.contains("<1024"), "{open}");
        assert!(locked.contains("<1024"), "{locked}");
        // The unlocked band withholds every control, so it may say so.
        assert!(open.contains("不提供生命周期操作"), "{open}");
        // The locked band names the narrower fact it can prove: no *lifecycle*
        // button is rendered. It may not claim the view offers nothing.
        assert!(
            locked.contains("不渲染生命周期按钮"),
            "the locked band must name what it withholds: {locked}"
        );
        assert!(
            !locked.contains("不提供生命周期操作"),
            "the locked band contradicts the one usable control on screen: {locked}"
        );
        for text in [open, locked] {
            assert!(
                !text.contains("不提供全部") && !text.contains("没有任何可用控件"),
                "{text}"
            );
        }
        // The detail sentence follows the same rule, and it is the same narrower
        // claim in both states: `lan-refresh` is rendered and enabled at every
        // width, so no unlocked detail may say "no usable button is rendered".
        // m-C: the old unlocked detail said exactly that, contradicting the one
        // usable control the page keeps beside it.
        let open_detail = band_detail(false);
        let locked_detail = band_detail(true);
        assert_ne!(open_detail, locked_detail);
        for detail in [open_detail, locked_detail] {
            assert!(
                detail.contains("不渲染生命周期按钮"),
                "the band must name the verbs it takes away: {detail}"
            );
            assert!(
                !detail.contains("不渲染可用按钮") && !detail.contains("没有任何可用控件"),
                "the refresh control survives the width, so the band may not deny it: {detail}"
            );
        }
        // Both name the control the width keeps: unlocked the toolbar refresh, and
        // locked the card's own exit read — the same one, read under its own name.
        assert!(open_detail.contains("刷新 status"), "{open_detail}");
        assert!(
            locked_detail.contains("刷新 status"),
            "the locked band must not hide the exit the width keeps: {locked_detail}"
        );
        for detail in [open_detail, locked_detail] {
            assert!(detail.contains("1024 px"), "{detail}");
            assert!(detail.contains("本地替代路径"), "{detail}");
        }
        // Neither sentence may offer a lifecycle verb as the way out: the band's
        // command comes from `cli_alternative`, and these two are prose only.
        for text in [open, locked, open_detail, locked_detail] {
            assert!(!text.contains("loimi lan start"), "{text}");
            assert!(!text.contains("loimi lan stop"), "{text}");
        }
    }

    /// A failure envelope shaped like `api::ApiError::unknown_outcome`.
    fn envelope_failure(status: u16, stage: &str, kind: Option<&str>) -> ApiFailure {
        failure_with(status, stage, kind, None)
    }

    /// The same envelope, with the `details` an unresolved lifecycle failure
    /// carries. Kept separate so a test that wants to prove what the page does
    /// *without* the field uses `envelope_failure` and one that wants the real
    /// wire shape uses this.
    fn failure_with(
        status: u16,
        stage: &str,
        kind: Option<&str>,
        details: Option<serde_json::Value>,
    ) -> ApiFailure {
        ApiFailure {
            status: Some(status),
            envelope: Some(Box::new(crate::api::ErrorEnvelope {
                schema_version: 1,
                captured_at: "2026-12-10T08:00:00Z".into(),
                source_revision: "loimi-0.3.0".into(),
                error: "fixture".into(),
                stage: stage.into(),
                kind: kind.map(str::to_string),
                outcome: None,
                details: details.map(|value| {
                    serde_json::from_value(value).expect("the fixture is a valid details object")
                }),
            })),
            network: false,
        }
    }

    /// The envelope `ApiError::unknown_outcome` actually sends, field for field.
    fn unresolved_envelope(kind: &str) -> ApiFailure {
        failure_with(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some(kind),
            Some(serde_json::json!({
                "status_path": LAN_STATUS_PATH,
                "retry": "query_status_first",
                "operator_action": LAN_OPERATOR_ACTION,
                "operator_action_note": crate::lan::UNKNOWN_SELF_HEAL_LIMIT,
            })),
        )
    }

    #[test]
    fn an_unknown_lifecycle_outcome_is_named_and_offers_exactly_one_exit() {
        // `503 lan_outcome_unknown` is not a failure: the blocking work was never
        // cancelled, so the slice may have started or stopped anyway. Treating it as
        // a failure invites the retry that turns one unanswered start into two.
        let unknown = unknown_outcome(&envelope_failure(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("outcome_unknown"),
        ))
        .expect("503 lan_outcome_unknown is an unknown outcome");
        assert_eq!(unknown.stage, LAN_OUTCOME_UNKNOWN_STAGE);
        assert_eq!(unknown.kind.as_deref(), Some("outcome_unknown"));
        // One exit, and it is the status read — never the verb that just failed.
        assert_eq!(unknown.exit_path(), LAN_STATUS_PATH);
        assert_eq!(unknown.exit_path(), "/api/v1/lan/status");
        let sentence = unknown.sentence();
        assert!(sentence.contains(LAN_OUTCOME_UNKNOWN_STAGE), "{sentence}");
        assert!(sentence.contains(LAN_STATUS_PATH), "{sentence}");
        assert!(sentence.contains("不重试"), "{sentence}");
        assert!(
            !sentence.contains("请重试"),
            "the sentence must not offer a retry: {sentence}"
        );

        // `lifecycle_busy` is the same state reached a different way: an earlier
        // call still holds the gate, so *this* request never started either.
        let busy = unknown_outcome(&envelope_failure(
            409,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("lifecycle_busy"),
        ))
        .expect("409 lifecycle_busy is also unresolved");
        assert_eq!(busy.kind.as_deref(), Some("lifecycle_busy"));
        assert_eq!(busy.exit_path(), LAN_STATUS_PATH);

        // A stage-only envelope (no `kind`) is still unresolved: the gateway named
        // the seam, and the seam is the mutation.
        let bare = unknown_outcome(&envelope_failure(503, LAN_OUTCOME_UNKNOWN_STAGE, None))
            .expect("the stage alone names the unknown outcome");
        assert_eq!(bare.kind, None);
        assert!(bare.sentence().contains("未提供"));
    }

    #[test]
    fn only_a_moved_status_observation_resolves_an_unknown_outcome() {
        // The exit is a read, and a read is only an answer when it differs from what
        // the screen already had. Treating any read as an answer would let the page
        // claim the call finished while the worker is still settling the slice.
        let unknown = unknown_outcome(&envelope_failure(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("outcome_unknown"),
        ))
        .unwrap()
        .with_baseline(LAN_RUNNING, "lan_running");
        assert_eq!(
            unknown.resolution(LAN_RUNNING, "lan_running"),
            UnknownResolution::Unchanged
        );
        // Either half moving is the gateway reporting a new state: a stop that landed
        // changes both, a partial settle changes the reason first.
        assert_eq!(
            unknown.resolution(LAN_STOPPED, "lan_stopped"),
            UnknownResolution::Moved
        );
        assert_eq!(
            unknown.resolution(LAN_RUNNING, "lan_stop_incomplete"),
            UnknownResolution::Moved
        );
        assert_eq!(
            unknown.resolution(LAN_RECOVERY, "lan_running"),
            UnknownResolution::Moved
        );
        // No baseline — a restored session, or a call sent from a view with no
        // observation — cannot be resolved by a read, and the screen must say that
        // rather than guess.
        let blind = UnknownOutcome {
            stage: LAN_OUTCOME_UNKNOWN_STAGE.into(),
            kind: Some("outcome_unknown".into()),
            baseline: None,
            verb: None,
            operator_action: None,
            operator_action_note: None,
        };
        assert_eq!(
            blind.resolution(LAN_STOPPED, "lan_stopped"),
            UnknownResolution::NoBaseline
        );
        // `with_baseline` is a builder, not a mutation of the derived state: the
        // stage and kind the gateway sent survive it.
        assert_eq!(unknown.stage, LAN_OUTCOME_UNKNOWN_STAGE);
        assert_eq!(unknown.kind.as_deref(), Some("outcome_unknown"));
    }

    #[test]
    fn an_exit_read_resolves_the_lock_only_when_the_observation_moved() {
        let unknown = unknown_outcome(&envelope_failure(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("outcome_unknown"),
        ))
        .unwrap()
        .with_baseline(LAN_RUNNING, "lan_running");
        // Moved: the read answered, and the answer is the gateway's own word.
        let (resolved, sentence) = after_status_read(&unknown, LAN_STOPPED, "lan_stopped");
        assert!(resolved, "a moved observation resolves the lock");
        assert!(sentence.contains("得到新状态"), "{sentence}");
        assert!(sentence.contains("锁解除"), "{sentence}");
        // Unchanged: still open, still locked, and the hint is to read again — never
        // to press a lifecycle verb.
        let (resolved, sentence) = after_status_read(&unknown, LAN_RUNNING, "lan_running");
        assert!(!resolved, "an identical observation proves nothing");
        assert!(sentence.contains("可能仍在执行"), "{sentence}");
        assert!(sentence.contains("锁保持"), "{sentence}");
        assert!(sentence.contains("不要重试"), "{sentence}");
        // No baseline: one read is not enough to conclude anything.
        let blind = UnknownOutcome {
            stage: LAN_OUTCOME_UNKNOWN_STAGE.into(),
            kind: None,
            baseline: None,
            verb: None,
            operator_action: None,
            operator_action_note: None,
        };
        let (resolved, sentence) = after_status_read(&blind, LAN_STOPPED, "lan_stopped");
        assert!(!resolved);
        assert!(sentence.contains("没有记录调用前的观察"), "{sentence}");
        assert!(sentence.contains("不要重试"), "{sentence}");
        // None of the three sentences ever proposes a lifecycle verb as the exit.
        for sentence in [UNKNOWN_RESOLVED, UNKNOWN_STILL_OPEN, UNKNOWN_NO_BASELINE] {
            assert!(sentence.contains("status"), "{sentence}");
        }
    }

    #[test]
    fn the_unknown_lock_makes_every_local_alternative_a_read_not_a_verb() {
        // Under the lock neither lifecycle verb may run, so the local command the
        // `<1024` band prints must be the status read — printing `start`/`stop` would
        // hand the operator exactly the retry the lock exists to prevent.
        for state in [LAN_RUNNING, LAN_STOPPED, LAN_RECOVERY] {
            let locked = with_unknown_lock(&policy(true, state), true);
            assert_eq!(cli_alternative(&locked), LAN_CLI_STATUS, "{state}");
            assert_eq!(
                band_alternative(&locked, locked.start.enabled, LAN_CLI_START),
                LAN_CLI_STATUS,
                "{state}"
            );
            assert_eq!(
                band_alternative(&locked, locked.stop.enabled, LAN_CLI_STOP),
                LAN_CLI_STATUS,
                "{state}"
            );
        }
        // Unlocked, the same slice keeps its own verb: the lock is the only thing
        // that changes the answer.
        assert_eq!(cli_alternative(&policy(true, LAN_RUNNING)), LAN_CLI_STOP);
        assert_eq!(cli_alternative(&policy(true, LAN_STOPPED)), LAN_CLI_START);
    }

    #[test]
    fn a_known_refusal_is_never_reclassified_as_an_unknown_outcome() {
        // The gateway's `verdict()` keys on `kind` for exactly this reason: a known
        // refusal is a known outcome and must stay one, or a script retries a call
        // the gateway already answered.
        for (status, stage, kind) in [
            (409u16, "lan_start", Some("already_started")),
            (400, "lan_start", Some("lan_disabled")),
            (500, "lan_stop", Some("lan_stop_incomplete")),
            (409, "lan_stop", Some("already_stopping")),
            (503, "lan_timeout", Some("lan_timeout")),
        ] {
            assert_eq!(
                unknown_outcome(&envelope_failure(status, stage, kind)),
                None,
                "{stage}/{kind:?} is a known answer"
            );
        }
        // No envelope means no named state at all — a network failure is its own
        // condition, not an unknown lifecycle outcome.
        let network = ApiFailure {
            status: None,
            envelope: None,
            network: true,
        };
        assert_eq!(unknown_outcome(&network), None);
        // A 503 *without* an envelope is not evidence of an unknown outcome either:
        // the client cannot see the gateway's word, so it must not invent one.
        let bare = ApiFailure {
            status: Some(503),
            envelope: None,
            network: false,
        };
        assert_eq!(unknown_outcome(&bare), None);
        // The stage is *not* the verdict. Every unresolved envelope carries
        // `stage=lan_outcome_unknown`, so a kind-first rule has to reject a known
        // refusal even when it arrives under that stage — otherwise a gateway (or a
        // proxy, or a stored record) could hand this page a locked POST for a call
        // whose outcome it already stated, and the operator would be told to stop
        // waiting for an answer that exists. Only a *missing* kind falls back to the
        // stage, which is the envelope the gateway really can send.
        for kind in [
            "already_started",
            "already_starting",
            "already_stopping",
            "lan_disabled",
            "lan_stop_incomplete",
            "lan_timeout",
        ] {
            assert_eq!(
                unknown_outcome(&envelope_failure(
                    503,
                    LAN_OUTCOME_UNKNOWN_STAGE,
                    Some(kind)
                )),
                None,
                "{LAN_OUTCOME_UNKNOWN_STAGE}/{kind} is still a known answer: kind decides"
            );
            assert!(
                !is_unresolved_kind(Some(kind), LAN_OUTCOME_UNKNOWN_STAGE),
                "{kind} must not hold the lock on the stage's word"
            );
        }
        // The two unresolved kinds hold the lock under *either* stage, because the
        // kind is what makes them unresolved, not the seam name.
        for kind in ["outcome_unknown", "lifecycle_busy"] {
            assert!(
                is_unresolved_kind(Some(kind), "lan_start"),
                "{kind} is unresolved whatever stage it names"
            );
        }
        // A kind that is neither published nor a known refusal is refused as well:
        // this page does not widen the lock to words it cannot account for.
        assert!(!is_unresolved_kind(
            Some("frobnicated"),
            LAN_OUTCOME_UNKNOWN_STAGE
        ));
        // And the stage-only fallback stays the one the gateway can really send.
        assert!(is_unresolved_kind(None, LAN_OUTCOME_UNKNOWN_STAGE));
        assert!(!is_unresolved_kind(None, "lan_start"));
    }

    #[test]
    fn the_unknown_lock_refuses_every_lifecycle_control_and_keeps_the_word() {
        // The lock is applied on top of the derived policy, so the last observation
        // the operator can see is not replaced by the lock: the word and the
        // recovery note stay, and only the controls become unavailable.
        for state in [LAN_RUNNING, LAN_STOPPED, LAN_RECOVERY, "封装中"] {
            let policy = policy(true, state);
            let locked = with_unknown_lock(&policy, true);
            assert!(!locked.start.enabled, "{state}");
            assert!(!locked.stop.enabled, "{state}");
            assert_eq!(locked.start.reason, Some(UNKNOWN_OUTCOME_LOCKED), "{state}");
            assert_eq!(locked.stop.reason, Some(UNKNOWN_OUTCOME_LOCKED), "{state}");
            assert_eq!(
                locked.word, policy.word,
                "the gateway's word survives {state}"
            );
            assert_eq!(locked.foreign, policy.foreign);
            assert_eq!(locked.recovery, policy.recovery);
            assert_eq!(locked.recovery_note, policy.recovery_note);
            // An unconfigured slice stays unconfigured under the lock: the two are
            // independent facts, and neither may hide the other.
            assert_eq!(locked.unconfigured, policy.unconfigured);
            // The lock names the state and the exit in one sentence, and says
            // outright that retrying is not the way out.
            let sentence = UNKNOWN_OUTCOME_LOCKED;
            assert!(sentence.contains(LAN_OUTCOME_UNKNOWN_STAGE), "{sentence}");
            assert!(sentence.contains("status"), "{sentence}");
            assert!(sentence.contains("重试不是出口"), "{sentence}");
        }
        // Without the lock the policy is returned untouched: the same call is used
        // on every render, so an "unlock" may never mutate the policy it was given.
        let running = policy(true, LAN_RUNNING);
        assert_eq!(with_unknown_lock(&running, false), running);
        assert!(with_unknown_lock(&running, false).stop.enabled);
        // The lock is not a recovery: `需恢复` keeps its own note, and the lock adds
        // no claim that anything was released.
        let recovery = with_unknown_lock(&policy(true, LAN_RECOVERY), true);
        assert!(recovery.recovery_note.unwrap().contains("需恢复"));
    }

    #[test]
    fn the_only_exit_from_an_unknown_outcome_is_the_published_status_path() {
        // The exit is pinned against `crates/loimi/src/lan_api.rs`'s own constant, so
        // a moved endpoint breaks this test instead of silently leaving the UI
        // telling the operator to read a path that no longer answers.
        let api = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/loimi/src/lan_api.rs"),
        )
        .expect("lan_api.rs is readable");
        assert!(
            api.contains(&format!(
                "pub const LAN_STATUS_PATH: &str = \"{LAN_STATUS_PATH}\";"
            )),
            "the UI's exit path must be the gateway's published path"
        );
        assert!(
            api.contains(LAN_OUTCOME_UNKNOWN_STAGE),
            "the stage word is the gateway's"
        );
        // The label is a read, not a verb: nothing on this control may read as a
        // lifecycle action, because there is no safe action to take.
        assert!(UNKNOWN_EXIT_LABEL.contains("刷新"));
        assert!(UNKNOWN_EXIT_LABEL.contains("唯一出口"));
        for verb in ["start", "stop", "启动", "停止"] {
            assert!(
                !UNKNOWN_EXIT_LABEL.contains(verb),
                "the exit must not be a lifecycle verb: {UNKNOWN_EXIT_LABEL}"
            );
        }
    }

    #[test]
    fn a_band_alternative_prefers_the_controls_own_verb_only_when_policy_allows_it() {
        let running = policy(true, LAN_RUNNING);
        // `stop` is allowed while running: its paragraph names stop.
        assert_eq!(
            band_alternative(&running, running.stop.enabled, LAN_CLI_STOP),
            LAN_CLI_STOP
        );
        // `start` is refused while running: its paragraph must fall back to stop.
        assert_eq!(
            band_alternative(&running, running.start.enabled, LAN_CLI_START),
            LAN_CLI_STOP
        );
        let stopped = policy(true, LAN_STOPPED);
        assert_eq!(
            band_alternative(&stopped, stopped.start.enabled, LAN_CLI_START),
            LAN_CLI_START
        );
        assert_eq!(
            band_alternative(&stopped, stopped.stop.enabled, LAN_CLI_STOP),
            LAN_CLI_START
        );
        let unconfigured = policy(false, LAN_STOPPED);
        assert_eq!(
            band_alternative(&unconfigured, unconfigured.start.enabled, LAN_CLI_START),
            LAN_CLI_STATUS
        );
    }

    /// The lock a page would have written for a `stop` sent while the slice was
    /// running: the shape every persistence test starts from.
    fn recorded_stop() -> UnknownOutcome {
        unknown_outcome(&envelope_failure(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("outcome_unknown"),
        ))
        .unwrap()
        .with_baseline(LAN_RUNNING, "lan_running")
        .with_verb(LAN_VERB_STOP)
    }

    #[test]
    fn a_recorded_lock_survives_a_refresh_with_its_baseline_kind_and_verb() {
        // A lock that only lives in memory dies with the document, and the fresh
        // page comes back unlocked while the call it guards is unanswered. The slot
        // is what stops that, so the round trip must preserve everything the exit
        // rule reads: the `(stage, kind)` pair, the observation the verb was sent
        // against, and the verb itself.
        let recorded = recorded_stop();
        let text = encode_unknown_record(&recorded).expect("a lock with a baseline can be stored");
        let restored = decode_unknown_record(&text).expect("what this client wrote, it can read");
        assert_eq!(restored, recorded);
        assert_eq!(restored.stage, LAN_OUTCOME_UNKNOWN_STAGE);
        assert_eq!(restored.kind.as_deref(), Some("outcome_unknown"));
        assert_eq!(
            restored.baseline,
            Some((LAN_RUNNING.to_string(), "lan_running".to_string()))
        );
        assert_eq!(restored.verb.as_deref(), Some(LAN_VERB_STOP));
        assert_eq!(restored.verb_label(), Some("停止 LAN（stop）"));
        // The restored lock is still held shut in the same way: its exit read only
        // resolves it when the observation moved, so a refresh restores a lock, not
        // an unlock.
        let (resolved, _) = after_status_read(&restored, LAN_RUNNING, "lan_running");
        assert!(
            !resolved,
            "a restored lock is not resolved by an identical read"
        );
        let (resolved, _) = after_status_read(&restored, LAN_STOPPED, "lan_stopped");
        assert!(
            resolved,
            "a moved observation still resolves the restored lock"
        );
        // Nothing else is in the record: no token, no URL, no business data.
        assert!(!text.contains("Bearer"), "{text}");
        assert!(!text.contains("10.14.0.1"), "{text}");
    }

    #[test]
    fn a_lock_with_no_observation_is_not_persisted_at_all() {
        // A record with no baseline can never be resolved by a read — the screen
        // would show `UNKNOWN_NO_BASELINE` forever. Writing one would therefore
        // create a lock nobody can clear, so it is refused at the source rather
        // than restored into a dead end.
        let blind =
            unknown_outcome(&envelope_failure(503, LAN_OUTCOME_UNKNOWN_STAGE, None)).unwrap();
        assert_eq!(blind.baseline, None);
        assert!(encode_unknown_record(&blind).is_none());
    }

    #[test]
    fn a_stored_record_is_refused_unless_it_is_one_this_client_could_have_written() {
        let good = serde_json::to_string(&serde_json::json!({
            "schema_version": 1,
            "stage": LAN_OUTCOME_UNKNOWN_STAGE,
            "kind": "outcome_unknown",
            "verb": LAN_VERB_START,
            "baseline_state": LAN_RUNNING,
            "baseline_reason": "lan_running",
        }))
        .unwrap();
        assert!(
            decode_unknown_record(&good).is_some(),
            "the serialized shape is the record"
        );

        // Each of these is a record the gateway's own contract rules out. A lock
        // restored from one would be a claim this client never made: a schema the
        // shape does not match, a *known refusal* masquerading as unresolved, or a
        // baseline that cannot be compared against.
        let mut cases: Vec<(&str, serde_json::Value)> = Vec::new();
        let base = || serde_json::from_str::<serde_json::Value>(&good).unwrap();
        cases.push(("schema 2", {
            let mut value = base();
            value["schema_version"] = serde_json::json!(2);
            value
        }));
        cases.push(("a known refusal", {
            let mut value = base();
            value["stage"] = serde_json::json!("lan_start");
            value["kind"] = serde_json::json!("already_started");
            value
        }));
        // The plainest tamper a stage-first rule would let through: every unresolved
        // envelope the gateway sends carries `stage=lan_outcome_unknown`, so a
        // record with that stage and a *known* kind would restore a lock for a call
        // the gateway already answered — and the operator would be told to retry
        // nothing for a question that has an answer. `kind` decides; the stage only
        // says where.
        cases.push(("a known refusal beside the unknown-outcome stage", {
            let mut value = base();
            value["stage"] = serde_json::json!(LAN_OUTCOME_UNKNOWN_STAGE);
            value["kind"] = serde_json::json!("already_started");
            value
        }));
        cases.push(("an unreadable kind beside the unknown-outcome stage", {
            let mut value = base();
            value["stage"] = serde_json::json!(LAN_OUTCOME_UNKNOWN_STAGE);
            value["kind"] = serde_json::json!("frobnicated");
            value
        }));
        cases.push(("a verb the gateway never accepts", {
            let mut value = base();
            value["verb"] = serde_json::json!("restart");
            value
        }));
        cases.push(("half a baseline", {
            let mut value = base();
            value["baseline_state"] = serde_json::Value::Null;
            value
        }));
        cases.push(("an empty baseline", {
            let mut value = base();
            value["baseline_state"] = serde_json::json!("");
            value
        }));
        cases.push(("a control character in the reason", {
            let mut value = base();
            value["baseline_reason"] = serde_json::json!("lan_running\n伪造的行");
            value
        }));
        cases.push(("an extra field", {
            let mut value = base();
            value["token"] = serde_json::json!("Bearer secret");
            value
        }));
        cases.push(("truncated", serde_json::json!(good[..good.len() / 2])));
        for (name, value) in cases {
            let text = serde_json::to_string(&value).unwrap();
            assert!(
                decode_unknown_record(&text).is_none(),
                "{name} must not restore as a lock"
            );
        }
        // A record whose `kind` is null is still unresolved when the stage names
        // the seam: that is the stage-only envelope the gateway really can send.
        let bare = serde_json::to_string(&serde_json::json!({
            "schema_version": 1,
            "stage": LAN_OUTCOME_UNKNOWN_STAGE,
            "kind": serde_json::Value::Null,
            "verb": serde_json::Value::Null,
            "baseline_state": LAN_STOPPED,
            "baseline_reason": "lan_stopped",
        }))
        .unwrap();
        let restored = decode_unknown_record(&bare).expect("the stage alone names the seam");
        assert_eq!(restored.kind, None);
        assert_eq!(restored.verb, None);
        assert_eq!(restored.verb_label(), None);
    }

    #[test]
    fn only_a_lock_the_store_did_not_take_is_a_refresh_hazard() {
        let recorded = recorded_stop();
        // The persisted lock comes back with the next document, so a refresh
        // releases nothing and the guard must not become a routine obstacle.
        assert_eq!(lan_lock_hazard(&recorded, true), None);
        let hazard = lan_lock_hazard(&recorded, false).expect("an in-memory lock is a hazard");
        assert!(hazard.contains("刷新"), "{hazard}");
        assert!(
            hazard.contains("仍然") || hazard.contains("仍未"),
            "{hazard}"
        );
        assert!(!hazard.contains("请重试"), "{hazard}");
        // A lock with no baseline cannot be persisted at all, and the answer is the
        // one that does not promise a reload.
        let blind = UnknownOutcome {
            stage: LAN_OUTCOME_UNKNOWN_STAGE.into(),
            kind: Some("lifecycle_busy".into()),
            baseline: None,
            verb: None,
            operator_action: None,
            operator_action_note: None,
        };
        let hazard = lan_lock_hazard(&blind, false).expect("a lock with no baseline is a hazard");
        assert!(hazard.contains("无法把该锁写入"), "{hazard}");
        assert!(hazard.contains("不要刷新"), "{hazard}");
    }

    #[test]
    fn the_lock_has_one_exit_and_the_shell_takes_it_only_when_the_card_cannot() {
        // Two exits would be two entries for one read, and one of them would have to
        // be the "retry" the state forbids. The card owns it exactly while it
        // renders, which it does only on /lan with both observations present.
        assert_eq!(exit_owner("/lan", true, true), LanExitOwner::Card);
        for (route, status, config) in [
            ("/lan", true, false),
            ("/lan", false, true),
            ("/lan", false, false),
            ("/overview", true, true),
            ("/network/interfaces", true, true),
            ("/operations/op-fixture", true, true),
        ] {
            assert_eq!(
                exit_owner(route, status, config),
                LanExitOwner::Shell,
                "{route} {status} {config}"
            );
        }
    }

    #[test]
    fn a_lifecycle_verb_is_only_recorded_when_it_is_one_of_the_two_published_words() {
        let base = recorded_stop();
        assert_eq!(base.verb.as_deref(), Some(LAN_VERB_STOP));
        assert_eq!(
            base.clone().with_verb(LAN_VERB_START).verb.as_deref(),
            Some(LAN_VERB_START)
        );
        // An unpublished word cannot be written into the evidence: the record keeps
        // what it had rather than claiming a verb the gateway never accepts.
        assert_eq!(
            base.clone().with_verb("restart").verb.as_deref(),
            Some(LAN_VERB_STOP)
        );
        assert_eq!(
            base.clone().with_verb("").verb.as_deref(),
            Some(LAN_VERB_STOP)
        );
    }

    // -----------------------------------------------------------------------
    // The named operator exit: restart_process, and the boundary behind it
    // -----------------------------------------------------------------------

    /// The action the page shows must be the gateway's own word, read from the
    /// envelope, never a word of this client's invention.
    ///
    /// The two unresolved kinds carry `details.operator_action=restart_process`.
    /// This client has no way to restart anything, so the field is evidence and
    /// nothing more — and a page that hard-coded the word instead of reading it
    /// would keep claiming an action after the gateway stopped offering one.
    #[test]
    fn the_operator_action_is_read_from_the_envelope_and_pinned_to_the_gateways_word() {
        assert_eq!(LAN_OPERATOR_ACTION, "restart_process");
        // The word is the gateway's constant, not a second spelling: the test reads
        // `lan_api.rs` the way the exit-path test does, so a rename breaks here.
        let api = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/loimi/src/lan_api.rs"),
        )
        .expect("lan_api.rs is readable");
        assert!(
            api.contains(&format!(
                "pub const LAN_OPERATOR_ACTION: &str = \"{LAN_OPERATOR_ACTION}\";"
            )),
            "the UI must name the action the gateway publishes"
        );
        for (kind, status) in [("outcome_unknown", 503), ("lifecycle_busy", 409)] {
            let unknown = unknown_outcome(&unresolved_envelope(kind)).expect(kind);
            assert_eq!(
                unknown.operator_action.as_deref(),
                Some(LAN_OPERATOR_ACTION)
            );
            assert_eq!(
                unknown.operator_action_label(),
                Some(LAN_OPERATOR_ACTION_LABEL),
                "{kind} {status}"
            );
            assert_eq!(
                unknown.operator_action_note(),
                Some(crate::lan::UNKNOWN_SELF_HEAL_LIMIT),
                "{kind}"
            );
            // The sentence names both halves of the exit, so "read status" is never
            // left on its own as a loop.
            let sentence = unknown.sentence();
            assert!(sentence.contains(LAN_OPERATOR_ACTION), "{sentence}");
            assert!(sentence.contains(LAN_STATUS_PATH), "{sentence}");
        }
    }

    /// An envelope without the field leaves the page saying so, not guessing.
    ///
    /// Two real envelopes lack it: an older gateway, and nothing at all when the
    /// lock was restored from a record written before the field existed. Filling
    /// in `restart_process` there would put a word on screen that no gateway said.
    #[test]
    fn an_envelope_that_names_no_operator_action_leaves_the_page_saying_so() {
        let legacy = unknown_outcome(&envelope_failure(
            503,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("outcome_unknown"),
        ))
        .expect("still an unknown outcome");
        assert_eq!(legacy.operator_action, None);
        assert_eq!(legacy.operator_action_label(), None);
        assert_eq!(legacy.operator_action_note(), None);
        let sentence = legacy.sentence();
        assert!(sentence.contains("信封未给出"), "{sentence}");
        assert!(sentence.contains("未收到该动作的具名值"), "{sentence}");
        assert!(!sentence.contains(LAN_OPERATOR_ACTION), "{sentence}");
        // The page still says exactly what it cannot do, so the missing field is not
        // a silent gap.
        assert!(UNKNOWN_NO_OPERATOR_ACTION.contains("operator_action"));
        assert!(!UNKNOWN_NO_OPERATOR_ACTION.contains(LAN_OPERATOR_ACTION));
    }

    /// A stored record cannot smuggle in an action, and an older record still
    /// restores as a lock.
    ///
    /// The record is written by this client, so the only action it may carry is
    /// the published one. A record without the field (written before it existed)
    /// is still a lock: refusing it would hand a refresh the unlock this whole
    /// state exists to prevent.
    #[test]
    fn a_stored_record_carries_only_the_published_action_and_an_older_one_still_locks() {
        let recorded = unknown_outcome(&unresolved_envelope("outcome_unknown"))
            .expect("unresolved")
            .with_baseline(LAN_RUNNING, "lan_running")
            .with_verb(LAN_VERB_STOP);
        let text = encode_unknown_record(&recorded).expect("a lock with a baseline is stored");
        assert!(
            text.contains("\"operator_action\":\"restart_process\""),
            "{text}"
        );
        let restored = decode_unknown_record(&text).expect("round trip");
        assert_eq!(restored, recorded);
        // An action this slice does not publish cannot be restored: the record would
        // put a suggestion on screen that no gateway ever made.
        let forged = text.replace("restart_process", "reboot_now");
        assert!(decode_unknown_record(&forged).is_none());
        // A record from before the field existed (no `operator_action`, no note) is
        // still a lock, and it says its action is unknown rather than inventing one.
        let legacy = serde_json::to_string(&serde_json::json!({
            "schema_version": 1,
            "stage": LAN_OUTCOME_UNKNOWN_STAGE,
            "kind": "outcome_unknown",
            "verb": LAN_VERB_STOP,
            "baseline_state": LAN_RUNNING,
            "baseline_reason": "lan_running",
        }))
        .unwrap();
        let restored = decode_unknown_record(&legacy).expect("an older record is still a lock");
        assert_eq!(restored.operator_action, None);
        assert_eq!(restored.baseline, recorded.baseline);
        assert!(
            !after_status_read(&restored, LAN_RUNNING, "lan_running").0,
            "an older record still holds its lock"
        );
    }

    /// The page states that it cannot carry the action out, and that nothing
    /// self-heals — the two claims an operator needs so "restart the process" is
    /// not read as advice among advice.
    #[test]
    fn the_page_states_that_it_cannot_restart_and_that_nothing_self_heals() {
        for text in [
            UNKNOWN_RESTART_NOT_OFFERED,
            crate::lan::UNKNOWN_SELF_HEAL_LIMIT,
            LAN_OPERATOR_ACTION_LABEL,
        ] {
            assert!(
                !text.contains("请重试") && !text.contains("try again"),
                "no exit may read as a retry: {text}"
            );
        }
        assert!(UNKNOWN_RESTART_NOT_OFFERED.contains("不能代为重启进程"));
        for forbidden in ["loimi lan start", "loimi lan stop"] {
            assert!(
                !crate::lan::UNKNOWN_SELF_HEAL_LIMIT.contains(forbidden),
                "the boundary must not offer a lifecycle verb: {forbidden}"
            );
            assert!(!LAN_OPERATOR_ACTION_LABEL.contains(forbidden));
        }
        // The label says *process*, not slice: a label reading "重启 LAN" would be
        // the verb this state forbids wearing a different hat.
        assert!(LAN_OPERATOR_ACTION_LABEL.contains("进程"));
        assert!(!LAN_OPERATOR_ACTION_LABEL.contains("重启 LAN"));
        // And the boundary names the mechanism that does not exist, so the operator
        // is not left waiting for a supervisor the slice never had.
        assert!(crate::lan::UNKNOWN_SELF_HEAL_LIMIT.contains("自愈"));
        assert!(crate::lan::UNKNOWN_SELF_HEAL_LIMIT.contains("不能取消"));
    }

    // -----------------------------------------------------------------------
    // The *record* refusals: the second `operator_action` family
    // -----------------------------------------------------------------------

    /// `details` shaped like `ApiError::from_error` builds for a classified
    /// record refusal: the action and its note come from core's table.
    fn record_refusal_envelope(kind: &str, action: &str, note: &str) -> ApiFailure {
        failure_with(
            409,
            "lan_forwarding",
            Some(kind),
            Some(serde_json::json!({
                "operator_action": action,
                "operator_action_note": note,
            })),
        )
    }

    /// The four namespace words are core's, word for word.
    ///
    /// The browser bundle cannot depend on `loimi-core` (it compiles a gateway),
    /// so the list is duplicated here — and the duplication is what makes it worth
    /// asserting: a rename in core must fail this test, not silently turn four
    /// explained refusals into four unknown ones on the screen.
    #[test]
    fn the_four_namespace_words_are_the_ones_core_exports() {
        let refusal = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../crates/loimi-core/src/lan/refusal.rs"),
        )
        .expect("refusal.rs is readable");
        let table = refusal
            .split("pub const NAMESPACE_KINDS: [&str; 4] = [")
            .nth(1)
            .expect("core exports NAMESPACE_KINDS")
            .split(']')
            .next()
            .expect("the array literal closes");
        let mut from_core: Vec<String> = table
            .split(',')
            .map(|entry| entry.trim())
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                // Entries are `forwarding::FOREIGN_NAMESPACE`-style paths, so the
                // constant name is resolved in the module the path names.
                entry.to_string()
            })
            .collect();
        assert_eq!(from_core.len(), NAMESPACE_KINDS.len(), "{from_core:?}");
        // Every UI word must be *some* core constant, and every core word must be
        // a UI word. Resolving the paths is what makes this an equality rather than
        // a substring match: a `forwarding::X` path whose constant reads `Y` is a
        // rename, and a rename is what must fail here.
        let forwarding = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../crates/loimi-core/src/lan/forwarding.rs"),
        )
        .expect("forwarding.rs is readable");
        let source_validation = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../crates/loimi-core/src/lan/source_validation.rs"),
        )
        .expect("source_validation.rs is readable");
        let mut resolved: Vec<String> = Vec::new();
        for entry in from_core.drain(..) {
            let Some((module, name)) = entry.split_once("::") else {
                panic!("a NAMESPACE_KINDS entry is not a module path: {entry}");
            };
            let text = match module {
                "forwarding" => &forwarding,
                "source_validation" => &source_validation,
                other => panic!("unexpected module in NAMESPACE_KINDS: {other}"),
            };
            let literal = text
                .split(&format!("pub const {name}: &str = "))
                .nth(1)
                .unwrap_or_else(|| panic!("core does not define {entry}"))
                .split(';')
                .next()
                .expect("the constant ends");
            let word = literal.trim().trim_matches('"');
            resolved.push(word.to_string());
        }
        assert_eq!(
            resolved, NAMESPACE_KINDS,
            "the UI's four namespace words must be core's, in core's order"
        );
        for word in NAMESPACE_KINDS {
            assert!(is_namespace_kind(word), "{word}");
        }
        assert!(!is_namespace_kind(LEGACY_BASELINE_KIND));
        assert!(!is_namespace_kind("forwarding_foreign"));
        assert!(!is_namespace_kind(""));
    }

    /// The two `operator_action` families never borrow each other's word.
    ///
    /// `restart_process` answers an uncancellable worker; the three record actions
    /// answer a *readable record in the way*, with zero writes. They share an
    /// envelope field and (for `lifecycle_busy`) a status code, so the separation
    /// has to be object identity on the word, never a prefix and never the HTTP
    /// status.
    #[test]
    fn a_record_action_is_never_the_lifecycle_restart() {
        assert_eq!(
            operator_action_family(LAN_OPERATOR_ACTION),
            OperatorActionFamily::LifecycleRestart
        );
        for action in [
            REPAIR_STATE_PATH,
            DELETE_STALE_RECORD,
            DELETE_LEGACY_BASELINE,
        ] {
            assert_ne!(action, LAN_OPERATOR_ACTION);
            assert_eq!(
                operator_action_family(action),
                OperatorActionFamily::RecordRefusal,
                "{action}"
            );
            assert!(
                record_operator_action_label(action).is_some(),
                "{action}: a published action must be glossed"
            );
        }
        // A lookalike is not classified: `refusal_facts` in core keys on the whole
        // word, and this page keys on it the same way.
        for lookalike in [
            "repair_state_path_typo",
            "repair",
            "delete_stale",
            "restart_process_now",
            "",
        ] {
            assert_eq!(
                operator_action_family(lookalike),
                OperatorActionFamily::Unrecognised,
                "{lookalike}"
            );
            assert_eq!(record_operator_action_label(lookalike), None, "{lookalike}");
        }
        // The three labels are three different sentences: one label for two
        // remedies would send one of the two operators to the wrong file.
        let labels: Vec<&str> = [
            REPAIR_STATE_PATH,
            DELETE_STALE_RECORD,
            DELETE_LEGACY_BASELINE,
        ]
        .iter()
        .filter_map(|action| record_operator_action_label(action))
        .collect();
        assert_eq!(labels.len(), 3);
        let mut unique = labels.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 3, "{labels:?}");
        // And none of them offers a lifecycle verb or the process restart.
        for label in labels {
            for forbidden in ["loimi lan start", "loimi lan stop", "restart_process"] {
                assert!(!label.contains(forbidden), "{label}");
            }
        }
    }

    /// A classified refusal is read from `details`, both halves required.
    ///
    /// Core's `RECORD_REFUSALS` declares `http_status`, `operator_action` and
    /// `operator_action_note` together, so a `409` carrying only the action is not
    /// one of these refusals: the note is the half that explains why a retry cannot
    /// work. Nothing is filled in when a half is missing.
    #[test]
    fn a_record_refusal_is_read_from_the_envelope_and_needs_both_halves() {
        for kind in NAMESPACE_KINDS {
            let refusal = record_refusal(&record_refusal_envelope(
                kind,
                REPAIR_STATE_PATH,
                "the record names another network namespace incarnation",
            ))
            .unwrap_or_else(|| panic!("{kind} is a classified refusal"));
            assert_eq!(refusal.kind.as_deref(), Some(kind));
            assert_eq!(refusal.stage, "lan_forwarding");
            assert_eq!(refusal.operator_action, REPAIR_STATE_PATH);
            assert!(refusal.action_is_known());
            assert_eq!(refusal.action_label(), "修记录路径（repair_state_path）");
            let sentence = refusal.sentence();
            assert!(
                sentence.contains("another network namespace incarnation"),
                "{sentence}"
            );
            assert!(
                sentence.contains(RECORD_ACTION_IS_NOT_A_RESTART),
                "{sentence}"
            );
        }
        // The legacy baseline is the fifth row and its own action.
        let legacy = record_refusal(&record_refusal_envelope(
            LEGACY_BASELINE_KIND,
            DELETE_LEGACY_BASELINE,
            "the file is a pre-global per-slice baseline",
        ))
        .expect("the pre-global baseline is classified");
        assert_eq!(
            legacy.action_label(),
            "删除旧式基线（delete_legacy_baseline）"
        );

        // An action without a note is not this family: the explanation is half the
        // contract, and inventing one here would be inventing a reason.
        let action_only = failure_with(
            409,
            "lan_forwarding",
            Some("forwarding_foreign_namespace"),
            Some(serde_json::json!({
                "operator_action": REPAIR_STATE_PATH,
                "operator_action_note": "   ",
            })),
        );
        assert_eq!(record_refusal(&action_only), None);
        let no_details = failure_with(
            409,
            "lan_forwarding",
            Some("forwarding_foreign_namespace"),
            None,
        );
        assert_eq!(record_refusal(&no_details), None);
        // A lifecycle envelope is *not* a record refusal even though `409` is also
        // how `lifecycle_busy` answers: the two families share a status, never a
        // branch.
        let busy = failure_with(
            409,
            LAN_OUTCOME_UNKNOWN_STAGE,
            Some("lifecycle_busy"),
            Some(serde_json::json!({
                "status_path": LAN_STATUS_PATH,
                "retry": "query_status_first",
                "operator_action": LAN_OPERATOR_ACTION,
                "operator_action_note": crate::lan::UNKNOWN_SELF_HEAL_LIMIT,
            })),
        );
        assert_eq!(record_refusal(&busy), None);
        // Only a classified kind permits quoting a future action.
        let unknown_word = record_refusal_envelope(
            "forwarding_foreign_namespace",
            "rewrite_the_file",
            "a word core never declared",
        );
        let quoted = record_refusal(&unknown_word).unwrap();
        assert!(!quoted.action_is_known());
        assert_eq!(quoted.action_row(), "rewrite_the_file");
        assert_eq!(quoted.operator_action_note, "a word core never declared");
        for (kind, action) in [
            ("forwarding_write", "rewrite_the_file"),
            ("forwarding_write", REPAIR_STATE_PATH),
            ("forwarding_foreign_namespace", LAN_OPERATOR_ACTION),
            ("forwarding_foreign_namespace", " "),
        ] {
            assert!(record_refusal(&record_refusal_envelope(kind, action, "note")).is_none());
        }
        let gloss = reason_note("forwarding_legacy_baseline").unwrap();
        assert!(gloss.contains("租约路径追加 .forwarding") && !gloss.contains("{lease_path}"));
        // And an envelope with no action at all stays what it was: a named failure.
        let plain = failure_with(500, "lan_forwarding", Some("forwarding_write"), None);
        assert_eq!(record_refusal(&plain), None);
        assert_eq!(
            operator_action_family("repair_state_path"),
            OperatorActionFamily::RecordRefusal
        );
    }

    /// The boundary the page states for this family, and the fallback for a word
    /// it does not know.
    #[test]
    fn the_page_states_that_a_record_action_is_not_a_restart() {
        assert!(RECORD_ACTION_IS_NOT_A_RESTART.contains("不是「重启进程」"));
        assert!(RECORD_ACTION_IS_NOT_A_RESTART.contains("零写"));
        assert!(RECORD_ACTION_IS_NOT_A_RESTART.contains("同一句拒绝"));
        assert!(!RECORD_ACTION_IS_NOT_A_RESTART.contains("请重试"));
        // The unknown-word sentence must not substitute a word of its own.
        assert!(UNKNOWN_RECORD_OPERATOR_ACTION.contains("不认识"));
        assert!(UNKNOWN_RECORD_OPERATOR_ACTION.contains("原样显示"));
        for forbidden in [
            REPAIR_STATE_PATH,
            DELETE_STALE_RECORD,
            DELETE_LEGACY_BASELINE,
        ] {
            assert!(!UNKNOWN_RECORD_OPERATOR_ACTION.contains(forbidden));
        }
    }
}
