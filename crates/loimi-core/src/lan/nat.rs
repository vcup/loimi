//! netfilter escape hatch: nftables MASQUERADE ownership.
//!
//! **Compiled only with the `nat-netfilter` Cargo feature.** This backend is not
//! the production path and never a default: it exists as an explicit escape hatch
//! for an operator who needs nftables semantics, and as the behavioural reference
//! the RFC/aperture tests compare against. The production LAN slice compiles
//! [`super::backend::NoneNatBackend`] and cannot call `nft` at all.
//!
//! `net.ipv4.ip_forward` is **not** owned here: forwarding is a kernel sysctl,
//! not a netfilter resource, and it is owned by
//! [`crate::lan::forwarding::ForwardingOwnership`] so that a backend which does
//! not rewrite anything still forwards correctly. This module composes that
//! ownership and adds exactly one thing: the table.
//!
//! The gateway owns exactly one nftables table, `ip loimi`. Ownership is decided
//! by readback, not by assumption:
//!
//! * a table that does not exist is created;
//! * a table that exists with our own chain layout **and our own owner comment**
//!   is adopted (idempotent) — a masquerade rule that is already there is never
//!   added twice;
//! * a table that exists with any other layout, or without our owner comment, is
//!   a foreign table and is refused without a single mutation — the operator's
//!   rules are not ours to delete.
//!
//! # The owner comment, and why the chain is not enough
//!
//! `ip loimi` is a single machine-global name, while the slice identity a gateway
//! serves is its lease file. Two gateways configured with different lease files
//! and different subnets (`10.14.0.0/24` and `10.99.0.0/24`, say) therefore meet
//! in one table, and the cross-process lease lock cannot exclude them: it is keyed
//! by lease file, and these two slices have different ones. With the chain as the
//! only claim, each side "adopted" the other's table: the second gateway appended
//! its own rule for its own `lan_cidr` to the first one's chain, and its `stop`
//! deleted the table the first was still forwarding through.
//!
//! The table therefore carries the identity of the slice that owns it, as a
//! table-level comment `loimi-lan:<lan_cidr>:<lease-digest>` (written by
//! [`NatController`] when it creates the table, parsed back out of every listing
//! that decides ownership). A listing that has our chain but a different comment —
//! an operator's table, or a sibling slice's — is *foreign*: `apply` refuses it,
//! `remove` refuses to delete it, `status` never claims it, and the post-`apply`
//! readback must see our comment or the call fails closed. A table that carries no
//! comment at all is foreign by the same rule: an uncommented `ip loimi` is a table
//! this build cannot prove it created, and guessing in the operator's favour is
//! what deleted a live gateway's table before.
//!
//! # Why the lease file is part of the identity, and the CIDR alone was not enough
//!
//! A slice is identified by its **lease file**, and two slices may legitimately
//! serve the same subnet from two different lease files: a staging gateway and a
//! production one on the same host, two pools that happen to use the same `/24`
//! notation, or a config that was copied and re-pathed. Those two slices have
//! different lease locks (the lock is keyed by lease file) and therefore never
//! exclude each other, while they still collide on the machine-global table name.
//! With the CIDR as the whole identity each side read the other's table as *its
//! own*: the second gateway adopted it, appended a second identical rule for the
//! same subnet, and its `stop` deleted the table the first was still forwarding
//! through. The exact same interleaving the CIDR dimension fixed for *different*
//! subnets, one level finer.
//!
//! The identity therefore carries the lease file too, as a stable digest:
//! `loimi-lan:<lan_cidr>:<16 hex>`, where the digest is FNV-1a over the configured
//! lease-path spelling. Three properties are deliberate:
//!
//! * **Stable, not random.** The identity a slice writes must still be the identity
//!   it reads after a restart, a rebuild or an upgrade, so it cannot come from a
//!   process-random hash seed (`std`'s `DefaultHasher` is unspecified across
//!   releases for exactly this reason). FNV-1a is a fixed published construction, so
//!   the same path yields the same comment in every process of every build.
//! * **The configured spelling, not a canonicalized path.** [`LanPlan`] is a pure
//!   configuration contract and does no filesystem work, so identity cannot depend
//!   on resolving `..`, symlinks or the working directory. Two configs that spell
//!   one file two ways are therefore two slices, and they refuse each other with
//!   zero mutation rather than guessing they are the same gateway. That is the
//!   fail-closed direction: the cost is an operator `nft delete table ip loimi`, not
//!   a silently deleted live table.
//! * **The pre-lease form is foreign.** A table commented `loimi-lan:<lan_cidr>`
//!   (the form this build wrote before the lease file was part of the identity)
//!   names no lease file at all, so it cannot be proven this slice's: it is refused
//!   with zero mutation like any other foreign table, and the refusal says which
//!   form was found so an operator knows the cleanup is theirs.
//!
//! Adoption leaves rules in our own chain alone: this controller never flushes
//! or rewrites a rule it did not add in the current call, so a stale rule from an
//! earlier configuration is *reported* (`apply` fails its readback with
//! `nat_readback` when the plan wants no rule but one is present) rather than
//! silently deleted. Removing such a rule is an operator action; the gateway
//! only ever proves which rules exist.
//!
//! After every mutation the table and `net.ipv4.ip_forward` are read back. A
//! mismatch rolls back **only what this call created** and restores the previous
//! forwarding value, and reports `需恢复`.
//!
//! The pre-apply `ip_forward` value is *durable*, not just in-memory: it is
//! persisted to `<lease_path>.forwarding` before the first mutation of a start.
//! Forwarding is machine-global state that outlives the process that changed it,
//! and the value to restore is known exactly once — before the first write. A
//! retry, a takeover by a new process, or a crash between `apply` and `remove`
//! must therefore find the same baseline instead of recording the *current* value
//! (which is already `1` because this gateway, or the attempt before it, enabled
//! it). Losing that record leaves a sysctl enabled by Loimi and no evidence of
//! what it was before: `remove` could then only guess, and guessing `0` would
//! disable forwarding some other tool had turned on.
//!
//! [`NatController::apply`] writes the baseline once and never overwrites it
//! ([`NatController::remove`] deletes it once ownership ends). A rollback and a
//! `remove` both restore **the same persisted value**, so a failed retry cannot
//! "restore" the `1` it just wrote.
//!
//! Ownership is a *process-local* claim over machine-global state. Two gateways
//! configured with one lease file would both adopt this table, and the second
//! one's `remove` would delete what the first still forwards through. That
//! interleaving is excluded one layer up, by the cross-process lease lock in
//! [`crate::lan::lock`], not by anything here: `NatController` deliberately has
//! no lock of its own, so a probe or a `stop` on a stopped slice stays a pure
//! observation instead of contending with a running gateway.
//!
//! The lease lock cannot exclude two gateways that serve **different** lease files:
//! those are two legitimate slices, and the lock is keyed by lease file. What they
//! share is the machine-global name `ip loimi`, so the table itself carries the
//! identity of the slice that owns it — see [`TABLE_COMMENT_PREFIX`] and
//! [`NatController::owner_comment`]. A table whose comment names another slice — a
//! different subnet, or the same subnet from another lease file — or no comment at
//! all, is foreign to both `apply`/`remove`/`status`; the cross-slice case is a
//! refusal with zero mutation, never an adoption.
//!
//! Two cleanups are distinct because they unwind different amounts of state:
//!
//! * `NatController::rollback` unwinds one failed `apply` in this process: it
//!   deletes the table only when this call created it, so a table adopted from an
//!   earlier run survives a failed apply;
//! * [`NatController::remove`] ends ownership (a normal stop): it deletes our own
//!   table whenever one is present, but it writes `ip_forward` **only to the
//!   persisted baseline**. Forwarding with no recorded baseline is not ours to
//!   rewrite, so a `remove` on a gateway that never applied anything is a pure
//!   observation.

use crate::{
    Error,
    lan::{
        backend::{NatAvailability, NatBackend, NatBackendKind, NatStatus},
        forwarding::{
            ForwardingOwnership, ForwardingSysctl, Observation as ForwardingObservation, ProcSysctl,
        },
        identity::lease_digest,
        plan::LanPlan,
    },
};
use std::{io, path::Path, process::Command, sync::Arc};

pub const TABLE_FAMILY: &str = "ip";
pub const TABLE_NAME: &str = "loimi";
pub const CHAIN_NAME: &str = "lan_postrouting";
pub const RULE_COMMENT: &str = "loimi-lan";

/// Prefix of the table-level owner comment: `loimi-lan:<lan_cidr>:<lease-digest>`.
///
/// The comment, not the chain, is what binds the machine-global `ip loimi` name to
/// one slice. `nft` accepts a table comment only when the table is created
/// (`nft create table ip loimi { comment "…" }`), and it never rewrites the comment
/// of a table that already exists — which is exactly the ownership question this
/// controller asks: *this call* creates the table with its identity stamped on it,
/// and every later readback proves the identity still matches before touching
/// anything.
///
/// The comment has three fields joined by `:`. The prefix stays the same string so a
/// reader and the parser keep one obvious anchor; the CIDR names the subnet the
/// masquerade rule forwards (two slices on one interface with different subnets);
/// the digest names the lease file (two slices on one interface with the *same*
/// subnet). Both are needed because the lock is keyed by lease file and the table
/// name is machine-global: a slice is a lease file, so the identity of the table has
/// to be a lease file.
pub const TABLE_COMMENT_PREFIX: &str = "loimi-lan:";

/// The owner comment this slice stamps on its table.
///
/// The CIDR is [`LanPlan::lan_cidr`], the same canonical network/prefixlen spelling
/// the masquerade rule and the status surfaces use, and the digest is
/// [`lease_digest`] of the configured [`LanPlan::lease_path`], so the identity a slice
/// writes and the identity it later compares are one string by construction.
pub fn owner_comment(lan_cidr: &str, lease_path: &Path) -> String {
    format!(
        "{TABLE_COMMENT_PREFIX}{lan_cidr}:{}",
        lease_digest(lease_path)
    )
}

/// True when `owner` is the **pre-lease** identity form, `loimi-lan:<lan_cidr>`.
///
/// This build wrote that form before the lease file was part of the identity. It
/// names a subnet but no slice, so it cannot be proven this gateway's — and it is
/// reported with its own wording because the operator's next action differs: the
/// table is a leftover of an earlier build of Loimi itself, not another operator's
/// rules. It is still refused with zero mutation, exactly like any foreign table.
fn is_pre_lease_comment(owner: &str, lan_cidr: &str) -> bool {
    owner == format!("{TABLE_COMMENT_PREFIX}{lan_cidr}")
}

/// One parsed line of an `nft list table` listing: its statement and **how many
/// blocks were open** when it appeared.
///
/// `nft` renders the listing as a brace-delimited tree, so the block depth is what
/// distinguishes the table's own statements from the statements of the blocks inside
/// it. Depth is derived from the braces and not from the leading whitespace: a
/// listing whose indentation was normalised (a fixture, a rewritten file, a `nft -j`
/// conversion) would otherwise move every statement, and ownership must not depend on
/// how far a renderer chose to indent.
///
/// For `table ip loimi {`, the table-level `comment "…"` sits at depth 1 (the table
/// block is open), while a chain comment sits at depth 2 (the table *and* the chain
/// are open). Braces inside a quoted string — a comment's text, an interface name —
/// are not structure, so quotes blank the line before it is counted.
fn listing_statements(listing: &str) -> Vec<(&str, usize)> {
    let mut depth = 0usize;
    let mut parsed = Vec::new();
    for line in listing.lines() {
        let line = line.trim();
        // A leading `}` closes the block whose contents came before, so the depth is
        // reduced *before* the line is recorded. A `}` line can never be an identity
        // statement, so its exact recorded depth does not matter.
        let mut body = line;
        while let Some(rest) = body.strip_prefix('}') {
            depth = depth.saturating_sub(1);
            body = rest.trim_start();
        }
        parsed.push((line, depth));
        let unquoted = strip_quoted(body);
        // `nft` prints `table ip loimi {`, but a listing can also be presented as the
        // brace-less statement `table ip loimi # handle 1` (a saved listing, a
        // hand-written fixture, `nft --handle` output that was reflowed). The table
        // *statement* is what opens the table block, so it counts as one even when
        // its brace is not on the line; otherwise every statement inside the table
        // would read as depth 0 and the table's own comment would be missed.
        let opens = unquoted.matches('{').count()
            + usize::from(unquoted.starts_with("table ") && !unquoted.contains('{'));
        depth = depth
            .saturating_add(opens)
            .saturating_sub(unquoted.matches('}').count());
    }
    parsed
}

/// `line` with everything inside double quotes replaced by spaces.
fn strip_quoted(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut inside = false;
    for character in line.chars() {
        if character == '"' {
            inside = !inside;
            out.push(' ');
        } else {
            out.push(if inside { ' ' } else { character });
        }
    }
    out
}

/// The table-level `comment "…"` a listing carries, if any.
///
/// `nft list table` renders the table comment as its own statement inside the table
/// block (`\tcomment "loimi-lan:10.14.0.0/24:<digest>"`, i.e. block depth 1), and it
/// renders a *chain* comment identically one level deeper (depth 2). Matching on "a line that starts with
/// `comment`" is therefore not enough — it was this parser's defect: a decoy chain
/// comment inside the table body was read as the table's identity, so ownership was
/// decided by whichever comment line happened to render first. The depth is the
/// whole claim: the table's identity is the depth-**1** statement, while anything
/// inside a `chain`/`set`/`map` block belongs to that block and never to the table.
///
/// A rule's own comment is part of its rule line (`… masquerade comment "loimi-lan"`)
/// and never starts a line, so it cannot answer the ownership question either.
fn table_owner(listing: &str) -> Option<&str> {
    listing_statements(listing)
        .into_iter()
        .filter(|(_, depth)| *depth == 1)
        .find_map(|(line, _)| {
            let quoted = line.strip_prefix("comment")?.trim_start();
            let inner = quoted.strip_prefix('"')?;
            let end = inner.find('"')?;
            Some(&inner[..end])
        })
}

/// True when the listing declares our chain (`chain lan_postrouting {`).
///
/// Matched by token, not by substring: a chain called `lan_postrouting_extra` is
/// not this slice's chain, and accepting it is the kind of near-miss that turns
/// "someone else's table" into an adopted one.
fn has_chain(listing: &str) -> bool {
    listing.lines().map(str::trim).any(|line| {
        line.strip_prefix("chain ")
            .and_then(|rest| rest.split_whitespace().next())
            == Some(CHAIN_NAME)
    })
}

/// One external command result. Exit status is data, not an error: nft reports
/// "no such table" on stderr with a non-zero status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == 0
    }
}

/// Command seam. Tests inject a scripted implementation; production runs `nft`.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, Error>;
}

/// Production runner. Arguments are passed as a vector, never through a shell,
/// so a pool or interface name can never be reinterpreted by a shell parser.
#[derive(Debug, Clone, Default)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, Error> {
        let output = Command::new(program).args(args).output().map_err(|error| {
            Error::new("lan_nat_command", format!("{program}: {error}")).with_kind(
                if error.kind() == io::ErrorKind::NotFound {
                    "command_missing"
                } else {
                    "command_failed"
                },
            )
        })?;
        Ok(CommandOutput {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Owns the `ip loimi` table, and composes the shared forwarding ownership.
///
/// [`NatController::baseline`] is the durable record (`<lease_path>.forwarding`)
/// of the `ip_forward` value observed **before this slice first wrote it**. It is
/// the only forwarding value a later `remove` or rollback may restore: without it,
/// nothing here changed the sysctl, so nothing here may rewrite it.
///
/// The forwarding half is [`ForwardingOwnership`], the same owner `nat-none`
/// composes: a kernel sysctl is not a netfilter resource, and two copies of the
/// baseline protocol would be two chances to lose the pre-state.
pub struct NatController {
    plan: LanPlan,
    runner: Arc<dyn CommandRunner>,
    forwarding: ForwardingOwnership,
    /// The namespace's reverse-path ownership for this slice, composed here for
    /// the same reason `nat-none` composes it: it is a kernel sysctl resource, not
    /// a netfilter one, and it is applied **after** the forwarding record is
    /// granted. A rewriting backend must not be the only one that validates
    /// sources: the audit's `P0-A` applies to both profiles.
    source_validation: crate::lan::source_validation::SourceValidation,
}

/// What one `apply` created, so a failure unwinds exactly that and no more.
enum Created {
    /// This call created the table: a rollback may delete it.
    Table,
    /// The table already existed (adopted): a rollback must leave it alone.
    Adopted,
}

impl NatController {
    pub fn new(plan: &LanPlan, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            plan: plan.clone(),
            runner,
            forwarding: ForwardingOwnership::system(plan),
            source_validation: crate::lan::source_validation::SourceValidation::system(plan),
        }
    }

    pub fn with_sysctl(
        plan: &LanPlan,
        runner: Arc<dyn CommandRunner>,
        sysctl: Arc<dyn ForwardingSysctl>,
    ) -> Self {
        Self {
            plan: plan.clone(),
            runner,
            forwarding: ForwardingOwnership::with_store(
                plan.lease_path(),
                plan.forwarding_state_path(),
                plan.netns().clone(),
                sysctl,
            ),
            // The real `/proc`: a fixture that turns the policy on supplies
            // `with_source_sysctl`, so no test reaches the host's `rp_filter`
            // through a seam it did not mean to open.
            source_validation: crate::lan::source_validation::SourceValidation::system(plan),
        }
    }

    /// Both sysctl halves replaced, for a test that exercises source validation.
    pub fn with_source_sysctl(
        mut self,
        source: Arc<dyn crate::lan::source_validation::RpFilterSysctl>,
    ) -> Self {
        self.source_validation =
            crate::lan::source_validation::SourceValidation::with_sysctl(&self.plan, source);
        self
    }

    /// Test convenience: the same namespace record, with a `ProcSysctl` rooted at
    /// `root` so `ip_forward` can be a temporary file.
    ///
    /// The record path is deliberately **not** moved: it is `lan.forwarding_state_path`
    /// from the plan, and a test that wanted a different record would be testing a
    /// different namespace than the one its config names. A fixture that needs both
    /// under one temporary directory sets `forwarding_state_path` in the config
    /// (see `state_path` in the test crate), which is also what an operator does.
    pub fn with_proc_root(self, root: std::path::PathBuf) -> Self {
        let state_path = self.plan.forwarding_state_path().to_path_buf();
        Self {
            forwarding: ForwardingOwnership::with_store(
                self.plan.lease_path(),
                state_path,
                self.plan.netns().clone(),
                Arc::new(ProcSysctl::new(root.join("net/ipv4"))),
            ),
            // The reverse-path half is rooted at the same fixture `/proc`, so a
            // test that points `ip_forward` at a temp directory points `rp_filter`
            // there too — one namespace, one root.
            source_validation: crate::lan::source_validation::SourceValidation::with_sysctl(
                &self.plan,
                Arc::new(crate::lan::source_validation::ProcRpFilter::new(
                    root.join("net/ipv4"),
                )),
            ),
            ..self
        }
    }

    /// The namespace's forwarding ownership record (not a per-slice file).
    pub fn baseline_path(&self) -> std::path::PathBuf {
        self.forwarding.state_path()
    }

    /// The baseline this slice owes, or `None` when it owns no forwarding.
    ///
    /// A record owned by another slice is **not** reported as a baseline: this slice
    /// must not restore a value another slice recorded. It is not silently `None`
    /// either — `status` reports the foreign ownership as its own observation.
    pub fn baseline(&self) -> Result<Option<String>, Error> {
        self.forwarding.baseline()
    }

    /// True when this slice still owes an `ip_forward` restore.
    ///
    /// A recorded baseline is a debt independent of the table: the table may be
    /// gone — deleted by an operator, by a failed readback, or by a predecessor's
    /// half-finished teardown — while the sysctl this gateway enabled is still on.
    /// A read failure counts as pending, because "cannot read the record" is not
    /// "there is no record".
    /// The reverse-path capability refusals, read-only.
    ///
    /// The same preflight the default backend uses: a namespace whose `conf.all` is
    /// `2` cannot honour `rp_filter`, and a named ingress that has no `rp_filter` in
    /// this namespace does not exist. Both are refused before the first `nft` call by
    /// [`crate::lan::service::LanService::start`], which is what keeps such a slice
    /// `已停用` rather than `需恢复`.
    pub fn capability_refusal(&self) -> Option<crate::Error> {
        self.source_validation.preflight()
    }

    pub fn forwarding_restore_pending(&self) -> bool {
        self.forwarding.restore_pending()
    }

    /// True when the namespace's reverse-path record still owes this slice a
    /// restore. A separate debt, reported separately.
    pub fn source_validation_restore_pending(&self) -> bool {
        self.source_validation.restore_pending()
    }

    /// The masquerade rule this plan wants, or `None` when `masquerade = false`.
    fn rule_spec(&self) -> Option<Vec<String>> {
        self.plan.masquerade().then(|| {
            vec![
                "ip".into(),
                "saddr".into(),
                self.plan.lan_cidr(),
                "oifname".into(),
                "!=".into(),
                self.plan.interface().to_owned(),
                "masquerade".into(),
                "comment".into(),
                RULE_COMMENT.into(),
            ]
        })
    }

    fn rule_text(&self) -> Option<String> {
        self.rule_spec().map(|spec| spec.join(" "))
    }

    /// True when our chain already carries the rule this plan wants.
    ///
    /// Ownership is a table-level fact, so a rule that survived an earlier
    /// `apply` must not be added a second time: two identical rules in one chain
    /// are two rules, and the table would drift away from its readback contract.
    fn rule_present(&self, listing: &str) -> bool {
        if self.rule_spec().is_none() {
            return false;
        }
        self.any_owned_rule(listing)
    }

    /// True when a masquerade rule carrying our comment is in the listing,
    /// regardless of what the current plan wants. This is what proves a rule the
    /// plan forbids is really absent: asking `rule_present` would answer `false`
    /// for `masquerade = false` by construction, which is the bug this distinguishes.
    fn any_owned_rule(&self, listing: &str) -> bool {
        listing.lines().map(str::trim).any(|line| {
            line.contains(&format!("saddr {}", self.plan.lan_cidr()))
                && line.contains("masquerade")
                && line.contains(RULE_COMMENT)
        })
    }

    /// The owner comment this plan's slice stamps on its table.
    pub fn owner_comment(&self) -> String {
        owner_comment(&self.plan.lan_cidr(), self.plan.lease_path())
    }

    /// Why `listing` is not this slice's table, or `None` when it is.
    ///
    /// Two claims, both required: our chain layout *and* our owner comment. Each
    /// alone names something a different slice can also hold — the chain name is a
    /// constant every Loimi gateway writes, and the comment is a plain string a
    /// sibling slice writes for its own subnet. Together they say "this build
    /// created this table for this subnet", which is the only claim `apply` may act
    /// on. The two failures are reported separately because an operator needs to
    /// know whether they are looking at their own rules (no chain) or another
    /// Loimi gateway's subnet (wrong comment).
    ///
    /// **A table that carries our comment but no chain is still refused.** It can
    /// only be a create that crashed between `add table` and `add chain`, and
    /// repairing it here would mean mutating a table whose creation never finished
    /// — the same "guess in the table's favour" reasoning that deleted live
    /// gateways before. The refusal is the pre-existing behaviour for a chain-less
    /// table (M2's in-call cleanup covers the non-crash case), it names both facts,
    /// and it is recoverable by one operator `nft delete table ip loimi`.
    ///
    /// **A pre-lease comment is its own refusal.** `loimi-lan:<lan_cidr>` — the form
    /// this build wrote before the lease file joined the identity — names a subnet
    /// but no slice, so it is foreign like any other comment. It is reported with its
    /// own wording because the operator's next step differs: that table is a leftover
    /// of an earlier build of Loimi, not another operator's rules. Nothing is
    /// repaired in place: re-stamping a comment would rewrite a table whose owner
    /// this call cannot prove, and the whole point of the identity is that an
    /// unprovable table is refused rather than guessed at.
    fn foreign_reason(&self, listing: &str) -> Option<String> {
        if !has_chain(listing) {
            return Some(format!("exists without the {CHAIN_NAME} chain"));
        }
        match table_owner(listing) {
            Some(owner) if owner == self.owner_comment() => None,
            Some(owner) if is_pre_lease_comment(owner, &self.plan.lan_cidr()) => Some(format!(
                "carries the pre-lease owner comment {owner:?}, which names no lease file and therefore no slice (this slice's is {:?})",
                self.owner_comment()
            )),
            Some(owner) => Some(format!("carries owner comment {owner:?}")),
            None => Some(String::from("carries no owner comment")),
        }
    }

    /// True when the listing is this slice's own table: our chain, our comment.
    fn owns(&self, listing: &str) -> bool {
        self.foreign_reason(listing).is_none()
    }

    /// Creates or adopts the owned table, then enables forwarding and reads back.
    ///
    /// `masquerade = false` installs no masquerade rule at all: the chain is
    /// still created, because the chain is what proves ownership, but a rule the
    /// operator disabled must never appear on the wire.
    pub fn apply(&self) -> Result<NatStatus, Error> {
        let observed = self.forwarding.read()?;
        // Ownership is decided before anything is recorded or mutated: a foreign
        // table is refused with the same zero-side-effect guarantee it had when
        // the baseline lived only in memory. Recording a pre-state for a start
        // that then refuses to touch anything would leave a file claiming this
        // gateway owes a restore.
        let existing = self.list_table()?;
        // The listing read for the ownership decision also answers whether the
        // rule is already installed: a table this call creates cannot carry it,
        // and an adopted table's listing is right here. Deciding from it keeps
        // `apply` to one list before the mutation and one after.
        let mut rule_installed = false;
        let created = match existing {
            None => Created::Table,
            Some(text) if self.owns(&text) => {
                rule_installed = self.rule_present(&text);
                Created::Adopted
            }
            Some(text) => {
                let reason = self
                    .foreign_reason(&text)
                    .unwrap_or_else(|| String::from("is not owned by this slice"));
                return Err(Error::new(
                    "lan_nat",
                    format!(
                        "nftables table {TABLE_FAMILY} {TABLE_NAME} {reason}; refusing to modify it (this slice's table is commented {:?})",
                        self.owner_comment()
                    ),
                )
                .with_kind("nat_foreign_table"));
            }
        };
        // Recorded *before* the first mutation and never overwritten: the true
        // pre-state is observable exactly once. A retry after a failed readback,
        // or a new process taking over a crashed gateway's table, would otherwise
        // record the `1` the earlier attempt wrote and lose the original value.
        let grant = self.forwarding.reserve_baseline(&observed)?;
        let (before, record_created) = (grant.before.clone(), grant.record_created);
        let created = match created {
            Created::Table => match self.create_table() {
                Ok(()) => Created::Table,
                // Nothing is owned and the sysctl was never written, so a
                // baseline this call created describes a pre-state that is still
                // the current one: keeping it would look like a debt to restore.
                Err(error) => {
                    if record_created {
                        let _ = self.forwarding.end_record();
                    }
                    return Err(error);
                }
            },
            Created::Adopted => Created::Adopted,
        };
        let fail =
            |error: Error| -> Error { self.rollback(&created, &before, record_created, error) };
        if let Some(text) = self.rule_text()
            && text.len() > 512
        {
            return Err(fail(
                Error::new("lan_nat", "generated rule is too long").with_kind("nat_rule_invalid"),
            ));
        }
        match self.rule_spec() {
            Some(spec) if !rule_installed => {
                let mut args = vec!["add", "rule", TABLE_FAMILY, TABLE_NAME, CHAIN_NAME];
                args.extend(spec.iter().map(String::as_str));
                let output = match self.runner.run("nft", &args) {
                    Ok(output) => output,
                    Err(error) => return Err(fail(error)),
                };
                if !output.success() {
                    return Err(fail(command_error(&output, "nat_rule")));
                }
            }
            // Adopting an already-installed rule, or a plan that wants no rule.
            Some(_) | None => {}
        }
        if let Err(error) = self.forwarding.write_enabled() {
            return Err(fail(error));
        }
        if let Err(error) = self.verify_applied(&before) {
            return Err(fail(error));
        }
        // Forwarding and the table are owned, so this slice may tighten the
        // namespace's reverse-path filtering. Applying it last keeps every earlier
        // failure's unwind below complete: nothing is left strict behind a rollback
        // that never reached this line.
        if let Err(error) = self.source_validation.apply() {
            // Unwind *this call's* reverse-path writes first, then the table, then
            // forwarding — the same order `remove` uses, so a packet is never
            // discarded by a filter whose record is already gone.
            return Err(fail(error));
        }
        Ok(self.status())
    }

    /// Unwinds one failed `apply`: only the resources this call created.
    ///
    /// An adopted table is left in place — it is earlier state, and a failed
    /// start must not delete a table that a previous run owned. This is the
    /// regression that made a bind failure look like a full stop.
    ///
    /// `before` is the **persisted** baseline, not a fresh read: after a first
    /// attempt wrote `1`, the current value is this gateway's own `1`, and
    /// "restoring" it would leave the sysctl enabled while claiming a rollback.
    /// When this call created the baseline file, a confirmed rollback deletes it
    /// too — the record exists to restore the pre-state, and it has just been
    /// restored.
    fn rollback(
        &self,
        created: &Created,
        before: &str,
        record_created: bool,
        error: Error,
    ) -> Error {
        let original = format!(
            "{}: {}",
            error.kind().unwrap_or("nat_error"),
            error.message()
        );
        let mut problems = Vec::new();
        if matches!(created, Created::Table)
            && let Err(cleanup) = self.delete_table()
        {
            problems.push(format!(
                "table_cleanup={}",
                cleanup.kind().unwrap_or("nat_table")
            ));
        }
        match self.forwarding.restore_owned(before) {
            // A rollback that restored the pre-state ends this attempt's record too:
            // the record exists to bring the sysctl back, and it is back.
            Ok(()) if record_created => {
                if let Err(clear) = self.forwarding.end_record() {
                    problems.push(format!(
                        "forwarding_state_clear={}",
                        clear.kind().unwrap_or("forwarding_state")
                    ));
                }
            }
            Ok(()) => {}
            Err(restore) => problems.push(format!(
                "forwarding_restore={}",
                restore.kind().unwrap_or("nat_readback")
            )),
        }
        if problems.is_empty() {
            return error;
        }
        Error::new(
            "lan_nat",
            format!(
                "apply failed ({original}); rollback incomplete: {}",
                problems.join(", ")
            ),
        )
        .with_kind(error.kind().unwrap_or("nat_rollback"))
    }

    fn verify_applied(&self, before: &str) -> Result<(), Error> {
        let text = self.list_table()?.ok_or_else(|| {
            Error::new("lan_nat", "readback: table disappeared after apply")
                .with_kind("nat_readback")
        })?;
        // The identity is re-proved, not assumed from the pre-apply read: the
        // table this call created must still carry this slice's comment, and an
        // adopted table must still be the one this slice adopted. A different
        // comment here means the table under the name changed hands between the
        // two reads, and reporting `运行中` over it would claim another slice's
        // rules as ours.
        if let Some(reason) = self.foreign_reason(&text) {
            return Err(Error::new(
                "lan_nat",
                format!(
                    "readback: nftables table {TABLE_FAMILY} {TABLE_NAME} {reason} after apply (this slice's is {:?})",
                    self.owner_comment()
                ),
            )
            .with_kind("nat_readback"));
        }
        // A rule the plan asks for must be there; a rule the plan forbids must be
        // absent. Checking only the first half let `masquerade = false` install a
        // rule and still report success.
        match self.rule_spec() {
            Some(_) if !self.rule_present(&text) => {
                return Err(Error::new(
                    "lan_nat",
                    format!(
                        "readback: masquerade rule for {} missing after apply",
                        self.plan.lan_cidr()
                    ),
                )
                .with_kind("nat_readback"));
            }
            None if self.any_owned_rule(&text) => {
                return Err(Error::new(
                    "lan_nat",
                    format!(
                        "readback: masquerade rule for {} present although lan.masquerade = false",
                        self.plan.lan_cidr()
                    ),
                )
                .with_kind("nat_readback"));
            }
            Some(_) | None => {}
        }
        let forwarding = self.forwarding.read()?;
        if forwarding != "1" {
            return Err(Error::new(
                "lan_nat",
                format!("readback: ip_forward is {forwarding} after apply (was {before})"),
            )
            .with_kind("nat_readback"));
        }
        Ok(())
    }

    /// Ends ownership: deletes our own table, then restores forwarding.
    ///
    /// Idempotent, and deliberately scoped: forwarding is written back only to the
    /// **persisted** baseline (`<lease_path>.forwarding`). A `remove` on a slice
    /// that never wrote forwarding has no baseline file and must not touch
    /// `ip_forward` at all — writing an assumed `0` there would break a gateway
    /// some other tool had enabled, and it made a failed start look like a
    /// successful teardown.
    ///
    /// The baseline is what makes a **new process** able to undo an old one's
    /// write: a gateway that died between `apply` and `remove` leaves forwarding
    /// enabled, and only the file says what it was before. When the restore and
    /// the table deletion are both confirmed, the baseline is deleted: ownership
    /// is over, and a record of a pre-state that has already been restored is
    /// stale evidence the next start must not inherit.
    pub fn remove(&self) -> Result<NatStatus, Error> {
        let existing = self.list_table()?;
        if let Some(text) = existing {
            // Deleting is the most destructive verb here, so it demands both
            // claims. `owned` alone would be a chain-shaped guess: a sibling slice
            // for another subnet writes the same chain name, and its table is
            // exactly what this gateway must not delete.
            if let Some(reason) = self.foreign_reason(&text) {
                return Err(Error::new(
                    "lan_nat",
                    format!(
                        "nftables table {TABLE_FAMILY} {TABLE_NAME} {reason}; refusing to delete it (this slice's table is commented {:?})",
                        self.owner_comment()
                    ),
                )
                .with_kind("nat_foreign_table"));
            }
            let output = self
                .runner
                .run("nft", &["delete", "table", TABLE_FAMILY, TABLE_NAME])?;
            if !output.success() {
                return Err(command_error(&output, "nat_table"));
            }
            let readback = self.list_table()?;
            if readback.is_some() {
                return Err(Error::new(
                    "lan_nat",
                    "readback: owned table still present after delete",
                )
                .with_kind("nat_readback"));
            }
        }
        // The table is gone (or was never ours); forwarding is released only to
        // the persisted baseline, and an unconfirmed restore keeps the record.
        //
        // The reverse-path half is released first: while this call is unwinding,
        // the forwarding this slice enabled is still on, so no packet is discarded
        // by a filter whose record has already been cleared. Both failures report;
        // folding one into the other's success is how `已停用` ends up covering a
        // sysctl this gateway never put back.
        let source = self.source_validation.release();
        let forwarding = self.forwarding.release();
        source?;
        forwarding?;
        Ok(self.status())
    }

    /// Observes without mutating: safe to call from status and probes.
    ///
    /// An unreadable table or sysctl is **not** "stopped". A read failure means
    /// the gateway cannot tell whether it still owns a masquerade rule, and a
    /// status word that claims `已停用` would invite a second start on top of a
    /// possibly live table.
    ///
    /// The state word follows the table, because the table is what proves
    /// ownership. A recorded baseline with no table of ours is deliberately *not*
    /// escalated here: this controller cannot tell a dead predecessor's residue
    /// from a live gateway's record, and that distinction belongs to the service
    /// layer, which knows whether it holds the slice ([`crate::lan::service`]).
    /// The debt itself is never forgotten: `remove` still restores it.
    pub fn status(&self) -> NatStatus {
        let nft_available =
            matches!(self.runner.run("nft", &["--version"]), Ok(output) if output.success());
        let table = self.list_table();
        let forwarding = self.forwarding.read();
        let (table, forwarding) = match (table, forwarding) {
            (Ok(table), Ok(forwarding)) => (table, Some(forwarding)),
            (Err(error), _) => return unreadable(&error, nft_available),
            (_, Err(error)) => return unreadable(&error, nft_available),
        };
        // Ownership here means both claims, exactly as `apply`/`remove` mean it:
        // our chain *and* our owner comment. A table that carries our chain name
        // but another slice's comment is not ours, so `status` must not report
        // `运行中` over it — that word is what tells an operator this gateway is
        // forwarding, and a sibling slice's table proves nothing about this one.
        let owned = table.as_ref().is_some_and(|text| self.owns(text));
        let rule = table.as_ref().and_then(|text| {
            text.lines()
                .map(str::trim)
                .find(|line| line.contains("masquerade") && line.contains(RULE_COMMENT))
                .map(ToOwned::to_owned)
        });
        // The namespace's forwarding record, checked before the table because it
        // answers a question the table cannot: *who* owns `net.ipv4.ip_forward`.
        // `ip_forward == 1` never proves ownership (`nat-none` has no table at all),
        // and a record naming another slice means this one owns no forwarding no
        // matter what the sysctl reads. That is 需恢复 rather than 已停用 because the
        // operator's question at this point is "is this slice clean?", and a
        // namespace whose forwarding another slice owns is not a fact this slice may
        // summarise as "nothing of mine is here" without also naming the record.
        let record = self.forwarding.observe();
        let forwarding_owner = match &record {
            ForwardingObservation::Ours(state) => Some(state.owner.clone()),
            ForwardingObservation::Foreign(state) => Some(state.owner.clone()),
            _ => None,
        };
        let (state, reason) = match &record {
            ForwardingObservation::Foreign(state) => (
                "需恢复",
                format!(
                    "forwarding_foreign: {} is owned by lease {} (baseline {})",
                    self.forwarding.state_path().display(),
                    state.owner,
                    state.baseline
                ),
            ),
            ForwardingObservation::Legacy(path) => (
                "需恢复",
                format!(
                    "forwarding_legacy_baseline: {} is a pre-global per-slice record this build refuses to adopt",
                    path.display()
                ),
            ),
            // An earlier build's default record (B7's `forwarding-<inode>.toml`, or the
            // pre-B7 shared file) is the observation this backend used to miss
            // entirely: the derived name carries the cookie, so the old file was never
            // opened and the sysctl read as somebody else's. It is a debt now, named
            // with its own kind and with the value it carries, because that value is
            // the only evidence of the pre-state the older build observed.
            ForwardingObservation::Superseded(record) => (
                "需恢复",
                format!(
                    "{}: {} is an earlier build's default record ({}); it carries {:?} and \
                     names no namespace incarnation this build can place, so it is refused \
                     rather than adopted — read it, put net.ipv4.ip_forward back to the value \
                     it names if that is what this namespace should hold, delete it, and start \
                     again (this build writes {})",
                    crate::lan::forwarding::MISSING_NAMESPACE,
                    record.path.display(),
                    record.form.as_str(),
                    record.carried,
                    self.forwarding.state_path().display()
                ),
            ),
            ForwardingObservation::Unreadable(error) => (
                "需恢复",
                format!(
                    "forwarding_state_unreadable: {}: {}",
                    error.kind().unwrap_or("forwarding_state"),
                    error.message()
                ),
            ),
            // A record from another network namespace: the same rule as the default
            // backend's, for the same reason. `已停用`/`运行中` below would answer for
            // a namespace whose record this gateway cannot even read as its own.
            ForwardingObservation::ForeignNamespace(state) => (
                "需恢复",
                format!(
                    "{}: {} was written in network namespace {} by lease {} (baseline {}), \
                     so it cannot describe this namespace's forwarding",
                    crate::lan::forwarding::FOREIGN_NAMESPACE,
                    self.forwarding.state_path().display(),
                    state.netns,
                    state.owner,
                    state.baseline
                ),
            ),
            _ => match (&table, forwarding.as_deref()) {
                (Some(_), Some("1")) if owned => ("运行中", "nat_owned_table_present".to_owned()),
                (Some(_), Some("1")) => ("需恢复", "nat_foreign_table_present".to_owned()),
                // Forwarding may have been enabled by something else entirely. Only
                // a table that disappears under a running service is our drift; the
                // service layer detects that against its own phase.
                (None, Some(_)) => (
                    "已停用",
                    "nat_table_absent_forwarding_enabled_elsewhere".to_owned(),
                ),
                (Some(_), _) => ("需恢复", "nat_table_present_without_forwarding".to_owned()),
                (None, None) => ("需恢复", "forwarding_unreadable".to_owned()),
            },
        };
        let source = self.source_validation.status();
        NatStatus {
            backend: NatBackendKind::Netfilter.as_str(),
            available_backends: crate::lan::backend::compiled_backend_names(),
            state,
            reason,
            owned,
            forwarding,
            table: "ip loimi",
            chain: CHAIN_NAME,
            rule,
            nft_available,
            forwarding_owner,
            source_validation: source.policy,
            source_validation_interfaces: source.interfaces,
            source_validation_strict: source.strict,
            source_validation_reason: source.reason,
        }
    }

    fn list_table(&self) -> Result<Option<String>, Error> {
        let output = self
            .runner
            .run("nft", &["list", "table", TABLE_FAMILY, TABLE_NAME])?;
        if output.success() {
            return Ok(Some(output.stdout));
        }
        let text = format!("{}{}", output.stdout, output.stderr);
        if text.contains("No such file") || text.contains("No such") {
            return Ok(None);
        }
        Err(command_error(&output, "nat_readback"))
    }

    /// Creates the table and our chain. A chain failure after a successful
    /// `add table` deletes the half-built table instead of leaving it behind with
    /// no chain, where the next `apply` would refuse it as foreign.
    fn create_table(&self) -> Result<(), Error> {
        // `create`, not `add`: `create` fails with "File exists" when the table is
        // there, so a race that installed a table between the ownership read and
        // this call is reported instead of silently adopting it without ever
        // writing the owner comment. `add` returns success on an existing table and
        // leaves its comment alone, which would let this slice believe it owns a
        // table it never stamped.
        let comment = self.owner_comment();
        let table = self.runner.run(
            "nft",
            &[
                "create",
                "table",
                TABLE_FAMILY,
                TABLE_NAME,
                "{",
                "comment",
                &format!("\"{comment}\""),
                ";",
                "}",
            ],
        )?;
        if !table.success() {
            return Err(command_error(&table, "nat_table"));
        }
        let chain = self.runner.run(
            "nft",
            &[
                "add",
                "chain",
                TABLE_FAMILY,
                TABLE_NAME,
                CHAIN_NAME,
                "{",
                "type",
                "nat",
                "hook",
                "postrouting",
                "priority",
                "100",
                ";",
                "policy",
                "accept",
                ";",
                "}",
            ],
        )?;
        if !chain.success() {
            let mut error = command_error(&chain, "nat_chain");
            if let Err(cleanup) = self.delete_table() {
                error = Error::new(
                    "lan_nat",
                    format!(
                        "{}; half-created table cleanup failed: {}",
                        error.message(),
                        cleanup
                            .kind()
                            .map(|kind| format!("{kind}: {}", cleanup.message()))
                            .unwrap_or_else(|| cleanup.message().to_owned())
                    ),
                )
                .with_kind("nat_table");
            }
            return Err(error);
        }
        Ok(())
    }

    /// Deletes the table **only after proving it is ours**, so a future caller
    /// cannot reach `nft delete` on a table whose identity this slice does not hold.
    ///
    /// The current callers are both "this call created it" (a rollback of
    /// `Created::Table`, and `create_table`'s half-built cleanup), where the check
    /// is a tautology. It is here anyway because the invariant belongs to the
    /// destructive operation, not to an argument every caller must remember — the
    /// same reasoning that keeps the identity check in `remove` rather than in its
    /// callers.
    fn delete_table(&self) -> Result<(), Error> {
        if let Some(text) = self.list_table()?
            && let Some(reason) = self.foreign_reason(&text)
        {
            return Err(Error::new(
                "lan_nat",
                format!(
                    "nftables table {TABLE_FAMILY} {TABLE_NAME} {reason}; refusing to delete it (this slice's table is commented {:?})",
                    self.owner_comment()
                ),
            )
            .with_kind("nat_foreign_table"));
        }
        let output = self
            .runner
            .run("nft", &["delete", "table", TABLE_FAMILY, TABLE_NAME])?;
        if output.success() || format!("{}{}", output.stdout, output.stderr).contains("No such") {
            // A table that is already gone is a satisfied postcondition.
            return Ok(());
        }
        Err(command_error(&output, "nat_table"))
    }
}

/// Status when a read failed: `需恢复`, never `已停用`. `nft_available` is the
/// observation already made, so an absent binary is not reported as present.
fn unreadable(error: &Error, nft_available: bool) -> NatStatus {
    NatStatus {
        backend: NatBackendKind::Netfilter.as_str(),
        available_backends: crate::lan::backend::compiled_backend_names(),
        state: "需恢复",
        reason: format!(
            "nat_unreadable: {}: {}",
            error.kind().unwrap_or("nat_readback"),
            error.message()
        ),
        owned: false,
        forwarding: None,
        table: "ip loimi",
        chain: CHAIN_NAME,
        rule: None,
        nft_available,
        forwarding_owner: None,
        // An unreadable netfilter observation says nothing about the reverse-path
        // half, and inventing `off` here would report a policy this gateway never
        // configured. The caller fills these from its own observation.
        source_validation: crate::lan::source_validation::OFF,
        source_validation_interfaces: Vec::new(),
        source_validation_strict: false,
        source_validation_reason: String::from("source_validation_unreadable: nat readback failed"),
    }
}

fn command_error(output: &CommandOutput, stage: &'static str) -> Error {
    let message = format!(
        "nft exited {}: {}{}",
        output.status,
        output.stdout.trim(),
        output.stderr.trim()
    );
    Error::new(stage, message).with_kind(match stage {
        "nat_readback" => "nat_readback",
        "nat_table" => "nat_table",
        "nat_chain" => "nat_chain",
        _ => "nat_rule",
    })
}

/// The backend interface: what the LAN lifecycle sees, and nothing more.
///
/// `availability` is the escape hatch's own honest probe. It reports
/// `Unavailable` when `nft` cannot be executed at all, because `apply` would
/// otherwise fail mid-transaction with a command error whose kind
/// (`command_missing`) says less than the capability gap does.
impl NatBackend for NatController {
    fn kind(&self) -> NatBackendKind {
        NatBackendKind::Netfilter
    }

    fn availability(&self) -> NatAvailability {
        match self.runner.run("nft", &["--version"]) {
            Ok(output) if output.success() => NatAvailability::Available,
            Ok(_) => NatAvailability::Unavailable {
                why: "nft_unusable",
            },
            Err(error) if error.kind() == Some("command_missing") => {
                NatAvailability::Unavailable { why: "nft_absent" }
            }
            Err(_) => NatAvailability::Unavailable {
                why: "nft_unusable",
            },
        }
    }

    fn status(&self) -> NatStatus {
        NatController::status(self)
    }

    fn apply(&self) -> Result<NatStatus, Error> {
        NatController::apply(self)
    }

    fn remove(&self) -> Result<NatStatus, Error> {
        NatController::remove(self)
    }

    fn capability_refusal(&self) -> Option<crate::Error> {
        NatController::capability_refusal(self)
    }

    fn forwarding_restore_pending(&self) -> bool {
        self.forwarding.restore_pending()
    }

    fn source_validation_restore_pending(&self) -> bool {
        self.source_validation.restore_pending()
    }
}
