//! Bounded LAN service lifecycle for the failure-domain contract (P0-4/P0-5).
//!
//! Ordering is the contract. A start reserves the sockets **before** any NAT or
//! sysctl write: a bind failure owns nothing and is a retryable `已停用` with
//! the guard released. A corrupt lease file or a live foreign owner stops the
//! start with its cause named. Only a post-bind failure whose cleanup could not
//! be confirmed is `需恢复`, keeping the guard and the owned baseline. An
//! unprovable forwarding record (another namespace incarnation, an earlier
//! build's name, the pre-global file, or an unreadable file) is never adopted,
//! restored or deleted and does not block the start: the slice serves, claims
//! no ownership, and the observation reports `restore_pending`. Only a live
//! foreign owner refuses, and a stopped slice over one is recovery.
//!
//! The executor mutates resources in acquisition order and only it sees
//! defects; the declarative relation generates the reachable frontier.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
type Text = &'static str;

const DEPTH: usize = 4;
const RECORDS: [Text; 7] = [
    "absent",
    "ours",
    "foreign",
    "foreign_namespace",
    "superseded",
    "legacy",
    "unreadable",
];
const UNPROVABLE: [Text; 4] = [
    "foreign_namespace",
    "superseded",
    "legacy",
    "unreadable",
];
fn is_unprovable(record: Text) -> bool {
    UNPROVABLE.contains(&record)
}
const RULES: [Text; 33] = [
    "nat_is_applied_only_after_the_sockets_are_bound",
    "a_bind_failure_owns_no_kernel_state",
    "a_corrupt_lease_file_stops_the_start_before_any_bind",
    "a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard",
    "an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard",
    "a_live_foreign_owner_refuses_the_start_with_zero_writes",
    "an_unprovable_record_is_never_adopted_restored_or_written",
    "an_unprovable_record_does_not_block_the_start",
    "an_unprovable_record_does_not_make_a_stopped_slice_recovery",
    "a_successful_start_reaches_running",
    "a_failed_start_never_reports_running",
    "a_stopped_slice_over_a_live_foreign_owner_is_recovery",
    "a_stopped_slice_owing_a_baseline_is_recovery",
    "an_unreadable_sysctl_is_never_reported_stopped",
    "forwarding_drift_on_a_running_slice_is_recovery",
    "status_is_read_only",
    "running_requires_bound_sockets_the_book_a_guard_and_ownership",
    "start_twice_is_refused_without_effects",
    "a_second_owner_is_refused_without_effects",
    "in_flight_calls_are_refused_without_effects",
    "in_flight_is_never_reported_running",
    "start_entry_owns_nothing_yet",
    "stop_entry_releases_nothing_yet",
    "duplicate_stop_has_no_effects",
    "a_stop_with_failed_cleanup_is_recovery_with_the_guard_kept",
    "a_confirmed_stop_releases_everything_and_the_guard",
    "a_stop_never_writes_a_record_it_does_not_own",
    "a_stop_restores_the_recorded_baseline_with_its_release",
    "a_baseline_is_released_only_with_its_restore",
    "a_baseline_is_never_overwritten_by_a_start",
    "a_recovery_retry_reuses_the_parked_guard",
    "a_restart_preserves_the_durable_record_and_clears_the_process_state",
    "external_forwarding_is_never_claimed_as_ours",
];
const MUTANTS: [Text; 38] = [
    "nat-before-bind",
    "bind-failure-keeps-lock",
    "bind-failure-owns-state",
    "bind-failure-enters-recovery",
    "corrupt-book-enters-recovery",
    "confirmed-cleanup-reported-recovery",
    "unconfirmed-cleanup-reported-stopped",
    "failure-reported-running",
    "foreign-record-adopted",
    "foreign-start-proceeds",
    "unprovable-record-blocks-start",
    "unprovable-record-adopted",
    "unprovable-record-reported-recovery",
    "unreadable-reported-clean",
    "baseline-overwritten-by-adoption",
    "lock-second-owner-adopted",
    "lock-refusal-records-side-effects",
    "lock-not-reused-by-retry",
    "in-flight-start-during",
    "in-flight-stop-during",
    "in-flight-reported-running",
    "start-twice-second-apply",
    "status-writes-phase",
    "status-claims-running-on-disabled",
    "stopped-owned-baseline-reported-stopped",
    "stopped-foreign-reported-stopped",
    "stop-duplicate-effects",
    "stop-claims-stopped-while-owning",
    "stop-skips-nat-release",
    "stop-rewrites-unowned-forwarding",
    "unprovable-record-deleted-by-stop",
    "foreign-record-deleted-by-stop",
    "baseline-kept-after-release",
    "baseline-restore-from-transient-observation",
    "lock-kept-after-confirmed-unwind",
    "lock-released-while-owning",
    "restart-claims-stopped-while-owning",
    "external-forwarding-claimed",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct State {
    phase: Text,
    reason: Text,
    record: Text,
    baseline: Option<Text>,
    forwarding: Text,
    sysctl_ok: bool,
    owned: bool,
    applied: bool,
    bound: bool,
    book: bool,
    lock: Text,
    binds: u8,
    unbinds: u8,
    applies: u8,
    removes: u8,
    refusals: u8,
    reads: u8,
    lock_acquires: u8,
    lock_refusals: u8,
}
impl Default for State {
    fn default() -> Self {
        Self {
            phase: "stopped",
            reason: "lan_disabled",
            record: "absent",
            baseline: None,
            forwarding: "0",
            sysctl_ok: true,
            owned: false,
            applied: false,
            bound: false,
            book: false,
            lock: "free",
            binds: 0,
            unbinds: 0,
            applies: 0,
            removes: 0,
            refusals: 0,
            reads: 0,
            lock_acquires: 0,
            lock_refusals: 0,
        }
    }
}
impl State {
    fn json(self) -> Value {
        json!({
            "phase": self.phase,
            "reason": self.reason,
            "record": self.record,
            "baseline": self.baseline,
            "forwarding": self.forwarding,
            "sysctl_ok": self.sysctl_ok,
            "owned": self.owned,
            "applied": self.applied,
            "bound": self.bound,
            "book": self.book,
            "lock": self.lock,
            "binds": self.binds,
            "unbinds": self.unbinds,
            "applies": self.applies,
            "removes": self.removes,
            "refusals": self.refusals,
            "reads": self.reads,
            "lock_acquires": self.lock_acquires,
            "lock_refusals": self.lock_refusals,
        })
    }
    fn refused(self) -> Self {
        Self {
            refusals: self.refusals + 1,
            ..self
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
struct Event {
    kind: Text,
    load: Text,
    nat: Text,
    bind: Text,
    cleanup: Text,
    acquire: Text,
    unbind: Text,
    remove: Text,
    record: Text,
    forwarding: Text,
}
impl Event {
    fn json(self) -> Value {
        let mut v = json!({});
        for (k, x) in [
            ("kind", self.kind),
            ("load", self.load),
            ("nat", self.nat),
            ("bind", self.bind),
            ("cleanup", self.cleanup),
            ("acquire", self.acquire),
            ("unbind", self.unbind),
            ("remove", self.remove),
            ("record", self.record),
            ("forwarding", self.forwarding),
        ] {
            if !x.is_empty() {
                v[k] = json!(x);
            }
        }
        v
    }
    fn start(self) -> bool {
        matches!(self.kind, "start" | "start_finish")
    }
    fn stop(self) -> bool {
        matches!(self.kind, "stop" | "stop_finish")
    }
}
fn events() -> Vec<Event> {
    let mut out = Vec::new();
    let empty = Event::default();
    for kind in ["start", "start_finish"] {
        for load in ["disabled", "corrupt", "ok"] {
            for nat in ["ok", "readback"] {
                for bind in ["ok", "bind_failed"] {
                    for cleanup in ["ok", "fail"] {
                        out.push(Event {
                            kind,
                            load,
                            nat,
                            bind,
                            cleanup,
                            forwarding: "0",
                            ..empty
                        });
                    }
                }
            }
        }
        for nat in ["command", "activate", "ok"] {
            for cleanup in ["ok", "fail"] {
                for forwarding in ["0", "1"] {
                    out.push(Event {
                        kind,
                        load: "ok",
                        nat,
                        bind: "ok",
                        cleanup,
                        forwarding,
                        ..empty
                    });
                }
            }
        }
        for acquire in ["held", "unopenable"] {
            out.push(Event {
                kind,
                load: "ok",
                nat: "ok",
                bind: "ok",
                cleanup: "ok",
                forwarding: "0",
                acquire,
                ..empty
            });
        }
    }
    for load in ["disabled", "corrupt", "ok"] {
        out.push(Event {
            kind: "start_begin",
            load,
            nat: "ok",
            bind: "ok",
            cleanup: "ok",
            forwarding: "0",
            ..empty
        });
    }
    for acquire in ["held", "unopenable"] {
        out.push(Event {
            kind: "start_begin",
            load: "ok",
            nat: "ok",
            bind: "ok",
            cleanup: "ok",
            forwarding: "0",
            acquire,
            ..empty
        });
    }
    for kind in ["stop", "stop_finish"] {
        for unbind in ["ok", "fail"] {
            for remove in ["ok", "fail"] {
                out.push(Event {
                    kind,
                    unbind,
                    remove,
                    ..empty
                });
            }
        }
    }
    out.push(Event {
        kind: "stop_begin",
        ..empty
    });
    out.push(Event {
        kind: "status",
        ..empty
    });
    for record in RECORDS {
        for forwarding in ["0", "1"] {
            out.push(Event {
                kind: "restart",
                record,
                forwarding,
                nat: "ok",
                ..empty
            });
        }
    }
    out.push(Event {
        kind: "restart",
        record: "absent",
        forwarding: "0",
        nat: "unreadable",
        ..empty
    });
    for forwarding in ["0", "1"] {
        out.push(Event {
            kind: "external_forwarding",
            forwarding,
            ..empty
        });
    }
    for record in RECORDS {
        out.push(Event {
            kind: "external_record",
            record,
            ..empty
        });
    }
    out.push(Event {
        kind: "sysctl_unreadable",
        ..empty
    });
    out.push(Event {
        kind: "sysctl_readable",
        ..empty
    });
    for kind in [
        "lock_acquire",
        "lock_release",
        "lock_holder_appears",
        "lock_holder_exits",
    ] {
        out.push(Event { kind, ..empty });
    }
    out
}
// One observation of the forwarding record and sysctl, derived from state.
#[derive(Clone, Copy, Debug)]
struct Obs {
    word: Text,
    reason: Text,
    owned: bool,
    restore_pending: bool,
}
fn obs(s: State) -> Obs {
    if !s.sysctl_ok {
        return Obs {
            word: "需恢复",
            reason: "forwarding_unreadable",
            owned: false,
            restore_pending: false,
        };
    }
    match s.record {
        "foreign" => Obs {
            word: "需恢复",
            reason: "forwarding_foreign",
            owned: false,
            restore_pending: false,
        },
        r if is_unprovable(r) => Obs {
            word: "已停用",
            reason: "nat_forwarding_pending",
            owned: false,
            restore_pending: true,
        },
        _ => {
            let (word, reason) = match (s.applied, s.forwarding) {
                (true, "1") => ("运行中", "nat_forwarding_owned"),
                (true, "0") => ("需恢复", "nat_forwarding_drift"),
                (false, "1") => ("已停用", "nat_forwarding_enabled_elsewhere"),
                _ => ("已停用", "nat_forwarding_disabled"),
            };
            Obs {
                word,
                reason,
                owned: s.owned,
                restore_pending: false,
            }
        }
    }
}
// Status projection: what a reader sees for the current phase and observation.
fn report(s: State) -> (Text, Text) {
    let o = obs(s);
    match s.phase {
        "running" => {
            if o.word == "运行中" || (o.restore_pending && !o.owned) {
                ("运行中", s.reason)
            } else {
                let reason = match o.reason {
                    "forwarding_unreadable" => "nat_drift: forwarding_unreadable",
                    "forwarding_foreign" => "nat_drift: forwarding_foreign",
                    "nat_forwarding_drift" => "nat_drift: nat_forwarding_drift",
                    _ => "nat_drift: nat_forwarding",
                };
                ("需恢复", reason)
            }
        }
        "stopped" => {
            if o.owned {
                ("需恢复", "nat_residual: owned")
            } else if o.word == "需恢复" {
                let reason = match o.reason {
                    "forwarding_unreadable" => "nat_residual: forwarding_unreadable",
                    "forwarding_foreign" => "nat_residual: forwarding_foreign",
                    "nat_forwarding_drift" => "nat_residual: nat_forwarding_drift",
                    _ => "nat_residual: observed",
                };
                ("需恢复", reason)
            } else if s.record == "ours" && s.baseline.is_some() {
                ("需恢复", "nat_residual: forwarding_restore_pending")
            } else {
                ("已停用", s.reason)
            }
        }
        _ => ("需恢复", s.reason),
    }
}
// Declarative successor relation: only this unmutated side generates the frontier.
fn oracle(s: State, e: Event) -> State {
    match e.kind {
        "restart" => restart(s, e),
        "external_forwarding" => State {
            forwarding: e.forwarding,
            ..s
        },
        "external_record" => external_record(s, e),
        "sysctl_unreadable" => State {
            sysctl_ok: false,
            ..s
        },
        "sysctl_readable" => State {
            sysctl_ok: true,
            ..s
        },
        "status" => State {
            reads: s.reads + 1,
            ..s
        },
        "lock_acquire" if s.lock == "free" => State { lock: "ours", ..s },
        "lock_release" if s.lock == "ours" && matches!(s.phase, "stopped" | "needs_recovery") => {
            State { lock: "free", ..s }
        }
        "lock_holder_appears" if s.lock == "free" => State { lock: "other", ..s },
        "lock_holder_exits" if s.lock == "other" => State { lock: "free", ..s },
        "start" | "start_begin" => start_oracle(s, e),
        "start_finish" if s.phase == "starting" => start_finish_oracle(s, e),
        "start_finish" => s.refused(),
        "stop" | "stop_begin" => stop_oracle(s, e),
        "stop_finish" if s.phase == "stopping" => release_oracle(s, e),
        "stop_finish" => s.refused(),
        _ => s,
    }
}
fn start_oracle(s: State, e: Event) -> State {
    if e.load == "disabled" {
        return s;
    }
    if matches!(s.phase, "running" | "starting" | "stopping") {
        return s.refused();
    }
    let mut t = s;
    if t.lock != "ours" {
        if t.lock == "other" || e.acquire == "held" || e.acquire == "unopenable" {
            t.lock_refusals += 1;
            t.refusals += 1;
            if t.lock != "other" && e.acquire == "held" {
                t.lock = "other";
            }
            if t.phase == "stopped" {
                t.reason = "lan_already_running";
            }
            return t;
        }
        t.lock = "ours";
        t.lock_acquires += 1;
    }
    t.phase = "starting";
    t.reason = "lan_starting";
    if e.kind == "start_begin" {
        return t;
    }
    start_finish_oracle(t, e)
}
fn start_finish_oracle(mut t: State, e: Event) -> State {
    if e.load == "corrupt" {
        t.phase = "stopped";
        t.reason = "lease_corrupt";
        t.lock = "free";
        t.refusals += 1;
        return t;
    }
    if e.bind == "bind_failed" {
        t.phase = "stopped";
        t.reason = "bind_failed";
        t.lock = "free";
        t.refusals += 1;
        return t;
    }
    t.binds += 1;
    t.applies += 1;
    if !t.sysctl_ok {
        // The backend reads the sysctl before it observes the record, so an
        // unreadable pre-state fails the attempt before any record form is
        // consulted. The unwind can only be confirmed when no restore write was
        // needed, which is every record except this slice's own.
        t.unbinds += 1;
        t.refusals += 1;
        if t.record == "ours" || e.cleanup != "ok" {
            t.phase = "needs_recovery";
            t.reason = "forwarding_unreadable";
            t.lock = "ours";
        } else {
            t.phase = "stopped";
            t.reason = "forwarding_unreadable";
            t.lock = "free";
        }
        return t;
    }
    if t.record == "foreign" {
        t.unbinds += 1;
        t.refusals += 1;
        if e.cleanup == "ok" {
            t.phase = "stopped";
            t.reason = "forwarding_foreign";
            t.lock = "free";
        } else {
            t.phase = "needs_recovery";
            t.reason = "cleanup_unconfirmed";
            t.lock = "ours";
        }
        return t;
    }
    if is_unprovable(t.record) {
        t.bound = true;
        t.book = true;
        t.phase = "running";
        t.reason = "lan_running";
        t.lock = "ours";
        return t;
    }
    if e.nat == "ok" {
        let pre = e.forwarding;
        if t.baseline.is_none() {
            t.baseline = Some(pre);
        }
        t.record = "ours";
        t.forwarding = "1";
        t.owned = true;
        t.applied = true;
        t.bound = true;
        t.book = true;
        t.phase = "running";
        t.reason = "lan_running";
        t.lock = "ours";
        return t;
    }
    let reason = match e.nat {
        "readback" => "nat_readback",
        "command" => "nat_command",
        "activate" => "nat_activate",
        _ => "nat_failure",
    };
    failure_oracle(t, e, reason, e.nat != "command")
}
fn failure_oracle(mut t: State, e: Event, reason: Text, applied_now: bool) -> State {
    let pre = e.forwarding;
    t.refusals += 1;
    if e.cleanup == "ok" {
        let restore = t.baseline.unwrap_or(pre);
        t.unbinds += 1;
        t.removes += 1;
        t.forwarding = restore;
        t.baseline = None;
        t.record = "absent";
        t.owned = false;
        t.applied = false;
        t.bound = false;
        t.book = false;
        t.phase = "stopped";
        t.reason = reason;
        t.lock = "free";
    } else {
        t.unbinds += 1;
        if t.baseline.is_none() {
            t.baseline = Some(pre);
        }
        t.record = "ours";
        t.forwarding = if applied_now { "1" } else { pre };
        t.owned = true;
        t.applied = applied_now;
        t.bound = false;
        t.book = false;
        t.phase = "needs_recovery";
        t.reason = "cleanup_unconfirmed";
        t.lock = "ours";
    }
    t
}
fn external_record(s: State, e: Event) -> State {
    let mut t = s;
    t.record = e.record;
    if e.record == "ours" {
        if t.baseline.is_none() {
            t.baseline = Some("0");
        }
    } else {
        // The record no longer names this slice: whatever it claimed to own is not
        // provable from the record any more, so the claim is dropped with it.
        t.baseline = None;
        t.owned = false;
        t.applied = false;
    }
    t
}
fn restart(s: State, e: Event) -> State {
    let mut t = State::default();
    t.record = e.record;
    t.forwarding = e.forwarding;
    t.sysctl_ok = e.nat != "unreadable";
    if e.record == "ours" {
        t.baseline = if s.record == "ours" {
            s.baseline.or(Some("0"))
        } else {
            Some("0")
        };
    }
    t.phase = "stopped";
    t.reason = "lan_disabled";
    t.lock = "free";
    t
}
fn stop_oracle(s: State, e: Event) -> State {
    let mut t = s;
    if matches!(t.phase, "starting" | "stopping") {
        return t.refused();
    }
    let o = obs(t);
    let debt = t.record == "ours" && t.baseline.is_some();
    if t.phase == "stopped" && !o.owned && !debt {
        if t.lock == "ours" {
            t.lock = "free";
        }
        return t;
    }
    if t.phase == "stopped" && t.lock == "other" {
        if !o.owned {
            return t;
        }
        t.phase = "needs_recovery";
        t.reason = "nat_residual_locked";
        return t;
    }
    if t.phase == "stopped" && t.lock == "free" {
        t.lock = "ours";
        t.lock_acquires += 1;
    }
    t.phase = "stopping";
    t.reason = "lan_stopping";
    if e.kind == "stop_begin" {
        return t;
    }
    release_oracle(t, e)
}
fn release_oracle(mut t: State, e: Event) -> State {
    t.unbinds += 1;
    t.bound = false;
    t.book = false;
    if e.unbind == "ok" && e.remove == "ok" {
        if t.record == "ours" {
            t.forwarding = t.baseline.unwrap_or(t.forwarding);
            t.baseline = None;
            t.record = "absent";
            t.removes += 1;
        }
        t.owned = false;
        t.applied = false;
        t.phase = "stopped";
        t.reason = "lan_stopped";
        t.lock = "free";
    } else {
        t.phase = "needs_recovery";
        t.reason = "lan_stop_incomplete";
        t.lock = "ours";
    }
    t
}
// Executor: resources are taken and released in acquisition order. Only this
// side sees defects; `m` names one to inject.
fn step(mut s: State, e: Event, m: Text) -> State {
    match e.kind {
        "restart" => step_restart(s, e, m),
        "external_forwarding" => {
            s.forwarding = e.forwarding;
            if m == "external-forwarding-claimed" && e.forwarding == "1" {
                s.record = "ours";
                s.baseline = Some("1");
                s.owned = true;
                s.applied = true;
            }
            s
        }
        "external_record" => {
            s.record = e.record;
            if e.record == "ours" {
                if s.baseline.is_none() {
                    s.baseline = Some("0");
                }
            } else {
                s.baseline = None;
                s.owned = false;
                s.applied = false;
            }
            s
        }
        "sysctl_unreadable" => {
            s.sysctl_ok = false;
            s
        }
        "sysctl_readable" => {
            s.sysctl_ok = true;
            s
        }
        "status" => step_status(s, e, m),
        "lock_acquire" if s.lock == "free" => {
            s.lock = "ours";
            s
        }
        "lock_release"
            if s.lock == "ours"
                && !matches!(s.phase, "starting" | "stopping" | "running") =>
        {
            s.lock = "free";
            s
        }
        "lock_holder_appears" if s.lock == "free" => {
            s.lock = "other";
            s
        }
        "lock_holder_exits" if s.lock == "other" => {
            s.lock = "free";
            s
        }
        "start" | "start_begin" => step_start(s, e, m),
        "start_finish" => {
            if s.phase != "starting" && m != "in-flight-start-during" {
                return s.refused();
            }
            step_start_finish(s, e, m)
        }
        "stop" | "stop_begin" => step_stop(s, e, m),
        "stop_finish" => {
            if s.phase != "stopping" && m != "in-flight-stop-during" {
                return s.refused();
            }
            step_release(s, e, m)
        }
        _ => s,
    }
}
fn step_status(mut s: State, _e: Event, m: Text) -> State {
    s.reads += 1;
    if m == "status-writes-phase" {
        if s.phase == "needs_recovery" && s.record == "ours" {
            s.phase = "running";
            s.reason = "lan_running";
        }
    }
    if m == "status-claims-running-on-disabled" {
        let o = obs(s);
        if o.word == "运行中" {
            s.phase = "running";
            s.reason = "lan_running";
        }
    }
    if m == "stopped-owned-baseline-reported-stopped"
        && s.phase == "stopped"
        && s.record == "ours"
        && s.baseline.is_some()
    {
        s.baseline = None;
    }
    if m == "stopped-foreign-reported-stopped" && s.phase == "stopped" && s.record == "foreign" {
        s.record = "absent";
    }
    if m == "unprovable-record-reported-recovery" && is_unprovable(s.record) {
        s.owned = true;
        s.applied = true;
    }
    if m == "unreadable-reported-clean" && !s.sysctl_ok {
        s.sysctl_ok = true;
        s.forwarding = "0";
    }
    if m == "in-flight-reported-running"
        && matches!(s.phase, "starting" | "stopping")
    {
        s.phase = "running";
        s.reason = "lan_running";
    }
    s
}
fn step_restart(mut s: State, e: Event, m: Text) -> State {
    let old_record = s.record;
    let old_baseline = s.baseline;
    s = State::default();
    s.record = e.record;
    s.forwarding = e.forwarding;
    s.sysctl_ok = e.nat != "unreadable";
    if e.record == "ours" {
        s.baseline = if old_record == "ours" {
            old_baseline.or(Some("0"))
        } else {
            Some("0")
        };
    }
    if m == "restart-claims-stopped-while-owning"
        && old_record == "ours"
        && old_baseline.is_some()
        && e.record == "ours"
    {
        s.baseline = None;
        s.record = "absent";
    }
    s
}
fn step_start(mut s: State, e: Event, m: Text) -> State {
    if e.load == "disabled" {
        return s;
    }
    if matches!(s.phase, "running" | "starting" | "stopping") {
        if m == "start-twice-second-apply" && s.phase == "running" {
            return step_start_finish(s, e, m);
        }
        if m == "in-flight-start-during" && s.phase == "starting" {
            return step_start_finish(s, e, m);
        }
        return s.refused();
    }
    if m == "in-flight-stop-during" && s.phase == "starting" {
        return step_start_finish(s, e, m);
    }
    if m == "lock-second-owner-adopted" && s.lock == "other" {
        s.lock = "ours";
        s.lock_acquires += 1;
    } else if m == "lock-second-owner-adopted" && s.phase == "needs_recovery" && s.lock == "ours" {
        s.lock_acquires += 1;
    } else if s.lock != "ours" {
        if s.lock == "other" || e.acquire == "held" || e.acquire == "unopenable" {
            s.lock_refusals += 1;
            s.refusals += 1;
            if s.lock != "other" && e.acquire == "held" {
                s.lock = "other";
            }
            if s.phase == "stopped" {
                s.reason = "lan_already_running";
            }
            if m == "lock-refusal-records-side-effects" {
                s.owned = true;
                s.applied = true;
                s.record = "ours";
                s.baseline = Some("0");
                s.applies += 1;
            }
            return s;
        }
        s.lock = "ours";
        s.lock_acquires += 1;
        if m == "lock-not-reused-by-retry" {
            s.lock_acquires += 1;
        }
    } else if m == "lock-not-reused-by-retry" {
        s.lock_acquires += 1;
    }
    s.phase = "starting";
    s.reason = "lan_starting";
    if e.kind == "start_begin" {
        return s;
    }
    step_start_finish(s, e, m)
}
fn step_start_finish(mut s: State, e: Event, m: Text) -> State {
    if e.load == "corrupt" {
        s.refusals += 1;
        if m == "corrupt-book-enters-recovery" || m == "bind-failure-enters-recovery" {
            s.phase = "needs_recovery";
            s.reason = "lease_corrupt";
            s.lock = "ours";
        } else {
            s.phase = "stopped";
            s.reason = "lease_corrupt";
            s.lock = "free";
        }
        return s;
    }
    if e.bind == "bind_failed" {
        s.refusals += 1;
        if m == "bind-failure-enters-recovery" {
            s.phase = "needs_recovery";
            s.reason = "bind_failed_after_nat_rollback";
            s.lock = "ours";
            s.applies += 1;
            return s;
        }
        s.phase = "stopped";
        s.reason = "bind_failed";
        s.lock = if m == "bind-failure-keeps-lock" { "ours" } else { "free" };
        if m == "bind-failure-owns-state" {
            s.applies += 1;
            s.owned = true;
            s.applied = true;
            s.record = "ours";
            s.baseline = Some(e.forwarding);
            s.forwarding = "1";
            s.bound = true;
            s.book = true;
        }
        return s;
    }
    if m != "nat-before-bind" {
        s.binds += 1;
    }
    s.applies += 1;
    if !s.sysctl_ok {
        s.unbinds += 1;
        s.refusals += 1;
        if s.record == "ours" || e.cleanup != "ok" {
            s.phase = "needs_recovery";
            s.reason = "forwarding_unreadable";
            s.lock = "ours";
        } else {
            s.phase = "stopped";
            s.reason = "forwarding_unreadable";
            s.lock = "free";
        }
        return s;
    }
    if s.record == "foreign" {
        if m == "foreign-record-adopted" {
            s.unbinds += 1;
            s.refusals += 1;
            s.record = "ours";
            s.baseline = Some(e.forwarding);
            s.forwarding = "1";
            s.owned = true;
            s.applied = true;
            s.bound = true;
            s.book = true;
            s.phase = "running";
            s.reason = "lan_running";
            return s;
        }
        if m == "foreign-start-proceeds" {
            s.bound = true;
            s.book = true;
            s.phase = "running";
            s.reason = "lan_running";
            return s;
        }
        s.unbinds += 1;
        s.refusals += 1;
        if e.cleanup == "ok" {
            s.phase = "stopped";
            s.reason = "forwarding_foreign";
            s.lock = "free";
        } else {
            s.phase = "needs_recovery";
            s.reason = "cleanup_unconfirmed";
            s.lock = if m == "lock-released-while-owning" { "free" } else { "ours" };
        }
        return s;
    }
    if is_unprovable(s.record) {
        if m == "unprovable-record-blocks-start" {
            s.unbinds += 1;
            s.refusals += 1;
            s.phase = "needs_recovery";
            s.reason = "cleanup_unconfirmed";
            s.lock = "ours";
            return s;
        }

        if m == "unprovable-record-adopted" {
            s.record = "ours";
            s.baseline = Some(e.forwarding);
            s.forwarding = "1";
            s.owned = true;
            s.applied = true;
        }
        s.bound = true;
        s.book = true;
        s.phase = "running";
        s.reason = "lan_running";
        s.lock = "ours";
        return s;
    }
    if e.nat == "ok" {
        let pre = e.forwarding;
        if s.baseline.is_none() || m == "baseline-overwritten-by-adoption" {
            s.baseline = Some(pre);
        }
        s.record = "ours";
        s.forwarding = "1";
        s.owned = true;
        s.applied = true;
        s.bound = true;
        s.book = true;
        s.phase = "running";
        s.reason = "lan_running";
        s.lock = "ours";
        return s;
    }
    let reason = match e.nat {
        "readback" => "nat_readback",
        "command" => "nat_command",
        "activate" => "nat_activate",
        _ => "nat_failure",
    };
    step_failure(s, e, m, reason, e.nat != "command")
}
fn step_failure(mut s: State, e: Event, m: Text, reason: Text, applied_now: bool) -> State {
    let pre = e.forwarding;
    s.refusals += 1;
    if e.cleanup == "ok" {
        let restore = s.baseline.unwrap_or(pre);
        s.unbinds += 1;
        s.removes += 1;
        s.forwarding = restore;
        s.baseline = None;
        s.record = "absent";
        s.owned = false;
        s.applied = false;
        s.bound = false;
        s.book = false;
        s.phase = "stopped";
        s.reason = reason;
        s.lock = "free";
        if m == "confirmed-cleanup-reported-recovery" {
            s.phase = "needs_recovery";
            s.reason = "cleanup_unconfirmed";
            s.lock = "ours";
        }
        if m == "failure-reported-running" {
            s.phase = "running";
            s.reason = "lan_running";
        }

    } else {
        s.unbinds += 1;
        if s.baseline.is_none() {
            s.baseline = Some(pre);
        }
        s.record = "ours";
        s.forwarding = if applied_now { "1" } else { pre };
        s.owned = true;
        s.applied = applied_now;
        s.bound = false;
        s.book = false;
        s.phase = "needs_recovery";
        s.reason = "cleanup_unconfirmed";
        s.lock = if m == "lock-released-while-owning" { "free" } else { "ours" };
        if m == "unconfirmed-cleanup-reported-stopped" {
            s.phase = "stopped";
            s.reason = reason;
            s.lock = "free";
            s.owned = false;
            s.applied = false;
            s.bound = false;
            s.book = false;
            s.baseline = None;
            s.record = "absent";
            s.forwarding = pre;
            s.removes += 1;
        }
    }
    s
}
fn step_stop(mut s: State, e: Event, m: Text) -> State {
    if matches!(s.phase, "starting" | "stopping") {
        if m == "in-flight-stop-during" && s.phase == "starting" {
            return step_release(s, e, m);
        }
        return s.refused();
    }
    let o = obs(s);
    let debt = s.record == "ours" && s.baseline.is_some();
    if s.phase == "stopped" && !o.owned && !debt {
        if m == "stop-duplicate-effects" {
            s.unbinds += 1;
            s.removes += 1;
            return s;
        }
        if s.lock == "ours" && m != "lock-kept-after-confirmed-unwind" {
            s.lock = "free";
        }
        return s;
    }
    if s.phase == "stopped" && s.lock == "other" {
        if !o.owned {
            return s;
        }
        s.phase = "needs_recovery";
        s.reason = "nat_residual_locked";
        return s;
    }
    if s.phase == "stopped" && s.lock == "free" {
        s.lock = "ours";
        s.lock_acquires += 1;
    }
    s.phase = "stopping";
    s.reason = "lan_stopping";
    if e.kind == "stop_begin" {
        return s;
    }
    step_release(s, e, m)
}
fn step_release(mut s: State, e: Event, m: Text) -> State {
    let old_record = s.record;
    s.unbinds += 1;
    s.bound = false;
    s.book = false;
    if e.unbind == "ok" && e.remove == "ok" {
        if m == "stop-skips-nat-release" {
            s.owned = false;
            s.applied = false;
            s.phase = "stopped";
            s.reason = "lan_stopped";
            s.lock = "free";
            return s;
        }
        if s.record == "ours" {
            let restore = if m == "baseline-restore-from-transient-observation" {
                "0"
            } else {
                s.baseline.unwrap_or(s.forwarding)
            };
            s.forwarding = restore;

            if m != "baseline-kept-after-release" {
                s.baseline = None;
            }
            s.record = "absent";
            s.removes += 1;
        } else if m == "unprovable-record-deleted-by-stop" && is_unprovable(old_record) {
            s.record = "absent";
            s.baseline = None;
            s.forwarding = "0";
            s.removes += 1;
        } else if m == "foreign-record-deleted-by-stop" && old_record == "foreign" {
            s.record = "absent";
            s.forwarding = "0";
            s.removes += 1;
        } else if m == "stop-rewrites-unowned-forwarding" {
            s.forwarding = s.baseline.unwrap_or("0");
        }
        s.owned = false;
        s.applied = false;
        s.phase = "stopped";
        s.reason = "lan_stopped";
        s.lock = if m == "lock-kept-after-confirmed-unwind" {
            "ours"
        } else {
            "free"
        };
    } else if m == "stop-claims-stopped-while-owning" {
        s.phase = "stopped";
        s.reason = "lan_stopped";
        s.lock = "free";
    } else {
        s.phase = "needs_recovery";
        s.reason = "lan_stop_incomplete";
        s.lock = if m == "lock-released-while-owning" { "free" } else { "ours" };
    }
    s
}
// Visibility of the interface-permission detail is not modelled; the contract
// above is the word and kind the operator sees.
fn violations(b: &State, e: Event, a: &State) -> Vec<Text> {
    let mut out: Vec<Text> = Vec::new();
    let mut fail = |yes: bool, name: Text| {
        if yes {
            out.push(name)
        }
    };
    let k = e.kind;
    let (word_a, _) = report(*a);
    let running = word_a == "运行中";
    let stopped = a.phase == "stopped";
    let unprovable = is_unprovable(a.record);
    let fresh_start = k == "start_finish" && b.phase == "starting";
    // Any refusal increments the counter. A *clean* refusal is one that took no
    // resource at all; a start refused by a live foreign owner or an unreadable
    // sysctl has already bound its sockets and attempted NAT, so it is a refusal
    // with cleanup, not a no-op.
    let refused = a.refusals > b.refusals;
    let zero_effect = a.refusals == b.refusals + 1
        && a.binds == b.binds
        && a.unbinds == b.unbinds
        && a.applies == b.applies
        && a.removes == b.removes;
    // A record this build cannot prove it may act on is never owned or restored.
    // An external replacement of the record is not this slice adopting it.
    fail(
        unprovable
            && k != "external_record"
            && (a.owned || a.baseline.is_some() || a.applied),
        "an_unprovable_record_is_never_adopted_restored_or_written",
    );
    // A running slice is one that holds its guard, sockets and book.
    fail(
        a.phase == "running" && !(a.lock == "ours" && a.bound && a.book),
        "running_requires_bound_sockets_the_book_a_guard_and_ownership",
    );
    // A stopped slice never hides residue: owned state, a live foreign owner, a
    // baseline it owes, or an unreadable sysctl each make it recovery.
    if stopped {
        fail(
            a.owned && word_a != "需恢复",
            "a_stopped_slice_owing_a_baseline_is_recovery",
        );
        fail(
            a.record == "ours" && a.baseline.is_some() && word_a != "需恢复",
            "a_stopped_slice_owing_a_baseline_is_recovery",
        );
        fail(
            a.record == "foreign" && word_a != "需恢复",
            "a_stopped_slice_over_a_live_foreign_owner_is_recovery",
        );
        fail(
            !a.sysctl_ok && word_a != "需恢复",
            "an_unreadable_sysctl_is_never_reported_stopped",
        );
    }
    // Bind precedes NAT: an attempt that applied NAT is one whose sockets bound.
    fail(
        a.applies > b.applies && a.binds == b.binds,
        "nat_is_applied_only_after_the_sockets_are_bound",
    );
    if k == "status" {
        let same_read = a.phase == b.phase
            && a.record == b.record
            && a.baseline == b.baseline
            && a.forwarding == b.forwarding
            && a.owned == b.owned
            && a.applied == b.applied
            && a.bound == b.bound
            && a.book == b.book
            && a.binds == b.binds
            && a.unbinds == b.unbinds
            && a.applies == b.applies
            && a.removes == b.removes
            && a.lock == b.lock
            && a.sysctl_ok == b.sysctl_ok
            && a.lock_acquires == b.lock_acquires
            && a.lock_refusals == b.lock_refusals;
        fail(!same_read, "status_is_read_only");
        fail(
            a.reads != b.reads + 1,
            "status_is_read_only",
        );
        // The status word of a stopped slice is derived from what it can prove.
        if b.phase == "stopped" {
            let owed = b.record == "foreign"
                || (b.record == "ours" && b.baseline.is_some())
                || !b.sysctl_ok
                || b.owned;
            fail(owed && word_a != "需恢复", "a_stopped_slice_owing_a_baseline_is_recovery");
            fail(
                !owed && word_a != "已停用" && is_unprovable(b.record),
                "an_unprovable_record_does_not_make_a_stopped_slice_recovery",
            );
        }
        return out;
    }
    if k == "external_forwarding" {
        fail(
            a.record != b.record || a.baseline != b.baseline || a.owned != b.owned
                || a.forwarding != e.forwarding,
            "external_forwarding_is_never_claimed_as_ours",
        );
    }
    if k == "restart" {
        fail(
            a.phase != "stopped" || a.owned || a.applied || a.bound || a.book
                || a.lock != "free" || a.record != e.record || a.forwarding != e.forwarding,
            "a_restart_preserves_the_durable_record_and_clears_the_process_state",
        );
        let expected = if e.record == "ours" {
            Some(b.baseline.unwrap_or("0"))
        } else {
            None
        };
        fail(
            a.baseline != expected,
            "a_restart_preserves_the_durable_record_and_clears_the_process_state",
        );
    }
    // A clean refusal leaves every resource exactly as it was.
    if zero_effect {
        let same = (
            a.record, a.baseline, a.forwarding, a.owned, a.applied, a.bound, a.book,
            a.binds, a.unbinds, a.applies, a.removes,
        ) == (
            b.record, b.baseline, b.forwarding, b.owned, b.applied, b.bound, b.book,
            b.binds, b.unbinds, b.applies, b.removes,
        );
        fail(!same, "a_second_owner_is_refused_without_effects");
    }
    if k == "start_finish" && b.phase != "starting" {
        fail(
            !zero_effect || a.phase != b.phase,
            "in_flight_calls_are_refused_without_effects",
        );
    }
    if k == "stop_finish" && b.phase != "stopping" {
        fail(!zero_effect, "in_flight_calls_are_refused_without_effects");
    }
    if k == "start_begin" && e.load != "disabled" && !refused {
        let untouched = a.phase == "starting"
            && a.binds == b.binds
            && a.unbinds == b.unbinds
            && a.applies == b.applies
            && a.removes == b.removes
            && a.record == b.record
            && a.baseline == b.baseline
            && a.forwarding == b.forwarding
            && a.bound == b.bound
            && a.book == b.book
            && a.owned == b.owned;
        fail(!untouched, "start_entry_owns_nothing_yet");
    }
    if k == "stop_begin" && a.phase == "stopping" {
        let untouched = a.binds == b.binds
            && a.unbinds == b.unbinds
            && a.applies == b.applies
            && a.removes == b.removes
            && a.record == b.record
            && a.baseline == b.baseline
            && a.forwarding == b.forwarding
            && a.bound == b.bound
            && a.book == b.book;
        fail(!untouched, "stop_entry_releases_nothing_yet");
    }
    if fresh_start && k == "start_finish" {
        // Load and bind failures are facts about the input or the host.
        if e.load == "corrupt" {
            fail(
                a.phase != "stopped" || a.binds != b.binds || a.applies != b.applies
                    || a.bound != b.bound || a.book != b.book || a.record != b.record
                    || a.owned != b.owned || a.baseline != b.baseline
                    || a.forwarding != b.forwarding,
                "a_corrupt_lease_file_stops_the_start_before_any_bind",
            );
        } else if e.bind == "bind_failed" {
            fail(
                a.phase != "stopped" || a.lock != "free" || a.applies != b.applies
                    || a.binds != b.binds || a.owned != b.owned || a.bound != b.bound
                    || a.book != b.book || a.record != b.record
                    || a.baseline != b.baseline || a.forwarding != b.forwarding,
                "a_bind_failure_owns_no_kernel_state",
            );
        } else {
            // The sockets are bound and NAT is attempted. The backend reads the
            // sysctl before it observes the record, so an unreadable pre-state
            // decides the outcome first; otherwise the record form does.
            if !b.sysctl_ok {
                fail(
                    !refused
                        || a.forwarding != b.forwarding
                        || a.owned != b.owned
                        || a.baseline != b.baseline,
                    "an_unreadable_sysctl_is_never_reported_stopped",
                );
                if b.record == "ours" || e.cleanup != "ok" {
                    fail(
                        a.phase != "needs_recovery" || a.lock != "ours",
                        "an_unreadable_sysctl_is_never_reported_stopped",
                    );
                } else {
                    fail(
                        a.phase != "stopped" || a.lock != "free",
                        "an_unreadable_sysctl_is_never_reported_stopped",
                    );
                }
            } else if b.record == "foreign" {
                fail(
                    !refused || a.record != "foreign" || a.forwarding != b.forwarding
                        || a.baseline != b.baseline || a.owned || a.phase == "running",
                    "a_live_foreign_owner_refuses_the_start_with_zero_writes",
                );
            } else if is_unprovable(b.record) {
                fail(
                    a.record != b.record || a.baseline != b.baseline
                        || a.forwarding != b.forwarding || a.owned,
                    "an_unprovable_record_is_never_adopted_restored_or_written",
                );
                fail(
                    a.phase != "running",
                    "an_unprovable_record_does_not_block_the_start",
                );
            } else if !refused && e.nat == "ok" {
                fail(a.phase != "running", "a_successful_start_reaches_running");
            }
            if refused {
                fail(running, "a_failed_start_never_reports_running");
                if !b.sysctl_ok {
                    // The unreadable branch above already checked the outcome;
                    // nothing here can confirm a cleanup that cannot read the
                    // sysctl it would have to restore.
                } else if b.record == "foreign" {
                    if e.cleanup == "ok" {
                        fail(
                            a.phase != "stopped" || a.lock != "free" || a.owned,
                            "a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard",
                        );
                    } else {
                        fail(
                            a.phase != "needs_recovery" || a.lock != "ours",
                            "an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard",
                        );
                    }
                } else if e.cleanup == "ok" {
                    fail(
                        a.phase != "stopped" || a.lock != "free" || a.owned
                            || a.baseline.is_some() || a.record == "ours",
                        "a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard",
                    );
                } else {
                    // An unconfirmed cleanup always keeps the guard. When the
                    // attempt had reached a provable forwarding record its NAT
                    // write may be live, so the owned baseline is kept too; an
                    // unprovable record was never written and is not adopted by
                    // the unwinding attempt.
                    let wrote_nat = !is_unprovable(b.record);
                    fail(
                        a.phase != "needs_recovery" || a.lock != "ours"
                            || (wrote_nat
                                && (a.record != "ours"
                                    || a.baseline.is_none()
                                    || !a.owned)),
                        "an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard",
                    );
                }
            }
        }
    }
    // The observed pre-state is recorded once and never overwritten by a start.
    if e.start() && b.baseline.is_some() && a.phase == "running" {
        fail(
            a.baseline != b.baseline,
            "a_baseline_is_never_overwritten_by_a_start",
        );
    }
    // A recovery retry reuses the guard this service parked.
    if e.start() && b.phase == "needs_recovery" && b.lock == "ours" && !refused {
        fail(
            a.lock_acquires != b.lock_acquires,
            "a_recovery_retry_reuses_the_parked_guard",
        );
    }
    // A baseline is released only together with the restore it names.
    if b.baseline.is_some()
        && a.baseline.is_none()
        && !matches!(k, "restart" | "external_record")
        && a.forwarding != b.baseline.unwrap()
    {
        fail(
            a.record != "absent" || a.forwarding != b.baseline.unwrap(),
            "a_baseline_is_released_only_with_its_restore",
        );
    }
    if e.stop() {
        fail(
            b.record != "ours"
                && (a.record != b.record || a.baseline != b.baseline || a.forwarding != b.forwarding),
            "a_stop_never_writes_a_record_it_does_not_own",
        );
        if k == "stop_finish" && b.phase == "stopping" {
            if e.unbind == "ok" && e.remove == "ok" {
                fail(
                    a.phase != "stopped" || a.lock != "free" || a.bound || a.book,
                    "a_confirmed_stop_releases_everything_and_the_guard",
                );
                fail(
                    b.record == "ours"
                        && (a.record != "absent" || a.baseline.is_some()
                            || a.forwarding != b.baseline.unwrap_or(a.forwarding)),
                    "a_stop_restores_the_recorded_baseline_with_its_release",
                );
            } else {
                fail(
                    a.phase != "needs_recovery" || a.lock != "ours",
                    "a_stop_with_failed_cleanup_is_recovery_with_the_guard_kept",
                );
            }
        }
        if k == "stop" || k == "stop_begin" {
            let clean_stop = b.phase == "stopped" && !b.owned
                && !(b.record == "ours" && b.baseline.is_some());
            if clean_stop {
                fail(
                    a.unbinds != b.unbinds || a.removes != b.removes
                        || a.binds != b.binds || a.applies != b.applies
                        || a.record != b.record || a.baseline != b.baseline
                        || a.forwarding != b.forwarding,
                    "duplicate_stop_has_no_effects",
                );
            }
        }
    }
    // Calls that arrive while a transaction is in flight are refused.
    if (k == "start" || k == "start_begin")
        && e.load != "disabled"
        && matches!(b.phase, "starting" | "stopping")
    {
        fail(
            !zero_effect || a.phase != b.phase,
            "in_flight_calls_are_refused_without_effects",
        );
    }
    if (k == "stop" || k == "stop_begin") && matches!(b.phase, "starting" | "stopping") {
        fail(
            !zero_effect || a.phase != b.phase,
            "in_flight_calls_are_refused_without_effects",
        );
    }
    // A second owner is refused before any resource is taken.
    if (k == "start" || k == "start_begin") && e.load != "disabled" && b.lock != "ours" {
        let held = b.lock == "other" || e.acquire == "held" || e.acquire == "unopenable";
        if held && b.phase != "running" {
            fail(
                !zero_effect || a.record != b.record || a.owned != b.owned
                    || a.bound != b.bound || a.book != b.book,
                "a_second_owner_is_refused_without_effects",
            );
        }
    }
    // Starting a running slice is refused without a second apply.
    if (k == "start" || k == "start_begin") && e.load != "disabled" && b.phase == "running" {
        fail(
            !zero_effect || a.lock != b.lock || a.record != b.record,
            "start_twice_is_refused_without_effects",
        );
    }
    fail(
        matches!(a.phase, "starting" | "stopping") && word_a != "需恢复",
        "in_flight_is_never_reported_running",
    );
    // A failed (non-running) start never reports running.
    if k == "start_finish" && b.phase == "starting" && refused {
        fail(running, "a_failed_start_never_reports_running");
    }
    // A running slice whose applied sysctl is off is drift, not clean.
    if a.phase == "running" && a.record == "ours" && a.applied && a.sysctl_ok
        && a.forwarding == "0" {
        fail(running, "forwarding_drift_on_a_running_slice_is_recovery");
    }
    out
}
fn exercises(m: Text, e: Event) -> bool {
    let k = e.kind;
    match m {
        "nat-before-bind" => e.start(),
        "bind-failure-keeps-lock" | "bind-failure-owns-state" | "bind-failure-enters-recovery" => {
            e.start() && e.bind == "bind_failed"
        }
        "corrupt-book-enters-recovery" => e.start() && e.load == "corrupt",
        "confirmed-cleanup-reported-recovery" | "unconfirmed-cleanup-reported-stopped" => {
            e.start() && e.cleanup == "fail" || (e.start() && e.cleanup == "ok")
        }
        "failure-reported-running" => e.start() && e.fail_apply(),
        "foreign-record-adopted" | "foreign-start-proceeds" => e.start(),
        "unprovable-record-blocks-start" | "unprovable-record-adopted" => e.start(),
        "unprovable-record-reported-recovery" | "unreadable-reported-clean" => k == "status",
        "baseline-overwritten-by-adoption" => e.start(),
        "lock-second-owner-adopted" | "lock-refusal-records-side-effects"
        | "lock-not-reused-by-retry" => matches!(k, "start" | "start_begin"),
        "in-flight-start-during" | "in-flight-stop-during" => {
            matches!(k, "start" | "start_begin" | "stop" | "stop_begin" | "start_finish" | "stop_finish")
        }
        "in-flight-reported-running" => matches!(k, "start_begin" | "stop_begin" | "status"),
        "start-twice-second-apply" => e.start(),
        "status-writes-phase" | "status-claims-running-on-disabled"
        | "stopped-owned-baseline-reported-stopped" | "stopped-foreign-reported-stopped" => {
            k == "status"
        }
        "stop-duplicate-effects" => matches!(k, "stop" | "stop_begin"),
        "stop-claims-stopped-while-owning" | "stop-skips-nat-release"
        | "stop-rewrites-unowned-forwarding" | "unprovable-record-deleted-by-stop"
        | "foreign-record-deleted-by-stop" | "baseline-kept-after-release"
        | "baseline-restore-from-transient-observation" | "lock-kept-after-confirmed-unwind"
        | "lock-released-while-owning" => e.stop(),
        "restart-claims-stopped-while-owning" => k == "restart",
        "external-forwarding-claimed" => k == "external_forwarding",
        _ => false,
    }
}
impl Event {
    fn fail_apply(self) -> bool {
        self.kind == "start_finish" && self.load == "ok" && self.bind == "ok"
            && !matches!(self.nat, "ok" | "")
    }
}
struct Node {
    state: State,
    trace: Vec<Event>,
}
fn reachable(events: &[Event]) -> Vec<Node> {
    let initial = State::default();
    let mut seen = HashSet::from([initial]);
    let mut nodes = vec![Node { state: initial, trace: vec![] }];
    let mut first = 0;
    for _ in 0..DEPTH {
        let end = nodes.len();
        for i in first..end {
            for &e in events {
                let state = oracle(nodes[i].state, e);
                if seen.insert(state) {
                    let mut trace = nodes[i].trace.clone();
                    trace.push(e);
                    nodes.push(Node { state, trace });
                }
            }
        }
        first = end;
    }
    nodes
}
#[derive(Default)]
struct Walk {
    checks: BTreeMap<Text, usize>,
    mismatches: usize,
    failed: BTreeSet<Text>,
    examples: Vec<Value>,
}
impl Walk {
    fn pairs(&self) -> usize {
        self.checks.values().sum()
    }
    fn run(&mut self, node: &Node, e: Event, m: Text) {
        *self.checks.entry(e.kind).or_default() += 1;
        let expected = oracle(node.state, e);
        let actual = step(node.state, e, m);
        let diff = actual != expected;
        self.mismatches += usize::from(diff);
        for name in diff
            .then_some("model_matches_independent_oracle")
            .into_iter()
            .chain(violations(&node.state, e, &actual))
        {
            self.failed.insert(name);
            if self.examples.len() < if m.is_empty() { 40 } else { 2 } {
                self.examples.push(json!({"invariant":name,"trace":node.trace.iter().map(|x| x.json()).collect::<Vec<_>>(),"event":e.json(),"expected":expected.json(),"actual":actual.json()}));
            }
        }
    }
}
fn verdict(pass: bool) -> Text {
    if pass { "passed" } else { "failed" }
}
fn mutant(m: Text, nodes: &[Node], events: &[Event]) -> Value {
    let selected: Vec<_> = events
        .iter()
        .copied()
        .filter(|&e| exercises(m, e))
        .collect();
    let kinds: BTreeSet<_> = selected.iter().map(|e| e.kind).collect();
    let walk = |early_stop| {
        let mut w = Walk::default();
        for node in nodes {
            for &e in &selected {
                w.run(node, e, m);
                if early_stop && !w.examples.is_empty() && w.checks.len() == kinds.len() {
                    return w;
                }
            }
        }
        w
    };
    let quick = walk(true);
    let w = walk(false);
    if w.pairs() != nodes.len() * selected.len() {
        return json!({"mutant":m,"status":"failed","reason":"pair count"});
    }
    if quick.checks.keys().collect::<BTreeSet<_>>() != w.checks.keys().collect::<BTreeSet<_>>() {
        return json!({"mutant":m,"status":"failed","reason":"seam coverage"});
    }
    let covered = !kinds.is_empty() && w.checks.len() == kinds.len();
    json!({"mutant":m,"status":verdict(w.mismatches>0&&covered),"models":[{"model":"lifecycle","status":verdict(!w.examples.is_empty()),"mismatches":w.mismatches,"pairs":w.pairs(),"declared_pairs":nodes.len()*selected.len(),"reachable_states":nodes.len(),"event_payloads":selected.len(),"event_checks":w.checks,"seam_kinds":kinds,"seam_kinds_exercised":covered,"counterexamples":w.examples}]})
}
pub fn check() -> Result<Value, String> {
    let events = events();
    let nodes = reachable(&events);
    let mut w = Walk::default();
    for node in &nodes {
        for &e in &events {
            w.run(node, e, "")
        }
    }
    let mutants: Vec<_> = MUTANTS.iter().map(|m| mutant(m, &nodes, &events)).collect();
    let invariants: BTreeMap<_, _> = RULES
        .iter()
        .copied()
        .chain(["differential_disabled"])
        .map(|name| (name, !w.failed.contains(name)))
        .collect();
    let pass = w.failed.is_empty() && mutants.iter().all(|v| v["status"] == "passed");
    Ok(
        json!({"status":verdict(pass),"coverage":{"reachable_states":nodes.len(),"event_payloads":events.len(),"state_event_pairs":w.pairs(),"declared_state_event_pairs":nodes.len()*events.len(),"event_checks":w.checks,"max_depth":DEPTH,"counterexamples_retained":w.examples.len(),"matrix":{"walked":true,"reason":"every reachable pair visited"},"differential":{"enabled":true,"pairs":w.pairs(),"mismatches":w.mismatches,"mutants":[]}},"invariants":invariants,"counterexamples":w.examples,"mutants":mutants}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_matrix() {
        let r = check().unwrap();
        assert_eq!(r["coverage"]["reachable_states"], 17_584);
        assert_eq!(r["coverage"]["event_payloads"], 121);
        assert_eq!(r["coverage"]["state_event_pairs"], 2_127_664);
        assert_eq!(r["counterexamples"], json!([]));
        assert_eq!(r["status"], "passed");
        let mutants = r["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 38);
        let expected = [
            "nat-before-bind",
            "bind-failure-keeps-lock",
            "bind-failure-owns-state",
            "bind-failure-enters-recovery",
            "corrupt-book-enters-recovery",
            "confirmed-cleanup-reported-recovery",
            "unconfirmed-cleanup-reported-stopped",
            "failure-reported-running",
            "foreign-record-adopted",
            "foreign-start-proceeds",
            "unprovable-record-blocks-start",
            "unprovable-record-adopted",
            "unprovable-record-reported-recovery",
            "unreadable-reported-clean",
            "baseline-overwritten-by-adoption",
            "lock-second-owner-adopted",
            "lock-refusal-records-side-effects",
            "lock-not-reused-by-retry",
            "in-flight-start-during",
            "in-flight-stop-during",
            "in-flight-reported-running",
            "start-twice-second-apply",
            "status-writes-phase",
            "status-claims-running-on-disabled",
            "stopped-owned-baseline-reported-stopped",
            "stopped-foreign-reported-stopped",
            "stop-duplicate-effects",
            "stop-claims-stopped-while-owning",
            "stop-skips-nat-release",
            "stop-rewrites-unowned-forwarding",
            "unprovable-record-deleted-by-stop",
            "foreign-record-deleted-by-stop",
            "baseline-kept-after-release",
            "baseline-restore-from-transient-observation",
            "lock-kept-after-confirmed-unwind",
            "lock-released-while-owning",
            "restart-claims-stopped-while-owning",
            "external-forwarding-claimed",
        ];
        for (m, name) in mutants.iter().zip(expected) {
            assert_eq!(m["mutant"], name);
            assert_eq!(m["status"], "passed", "{m}");
            let model = &m["models"][0];
            assert_eq!(model["seam_kinds_exercised"], true, "{m}");
            let witness = &model["counterexamples"][0];
            assert_ne!(witness["expected"], witness["actual"], "{m}");
        }
        assert_eq!(r["invariants"].as_object().unwrap().len(), 34);
    }
    #[test]
    fn retry_needs_no_new_guard_and_stop_restores_the_first_baseline() {
        let start = Event {
            kind: "start",
            load: "ok",
            nat: "ok",
            bind: "ok",
            cleanup: "ok",
            forwarding: "1",
            ..Event::default()
        };
        // A NAT readback failure whose cleanup cannot be confirmed keeps the
        // guard and the baseline it recorded from the pre-state.
        let failed = step(
            State::default(),
            Event {
                nat: "readback",
                cleanup: "fail",
                forwarding: "0",
                ..start
            },
            "",
        );
        assert_eq!(failed.phase, "needs_recovery");
        assert_eq!(failed.lock, "ours");
        assert_eq!(failed.baseline, Some("0"));
        // The retry reuses the parked guard: no second acquisition, and the
        // first observed baseline is not overwritten even though the sysctl now
        // reads 1 (the value the failed attempt may have written).
        let retry = step(failed, start, "");
        assert_eq!(retry.phase, "running");
        assert_eq!(retry.lock_acquires, failed.lock_acquires);
        assert_eq!(retry.baseline, Some("0"));
        assert_ne!(
            retry,
            step(failed, start, "baseline-overwritten-by-adoption")
        );
        assert_ne!(
            retry,
            step(failed, start, "lock-not-reused-by-retry")
        );
        // A confirmed stop restores that first baseline and releases the guard.
        let released = step(
            retry,
            Event {
                kind: "stop",
                unbind: "ok",
                remove: "ok",
                ..Event::default()
            },
            "",
        );
        assert_eq!(released.forwarding, "0");
        assert_eq!(released.baseline, None);
        assert_eq!(released.lock, "free");
        // A bind failure, by contrast, owns nothing: the guard is already free
        // and the next attempt acquires it fresh.
        let refused = step(
            State::default(),
            Event {
                bind: "bind_failed",
                ..start
            },
            "",
        );
        assert_eq!(refused.phase, "stopped");
        assert_eq!(refused.lock, "free");
        assert_eq!(refused.baseline, None);
        assert_eq!(refused.binds, 0);
        assert_eq!(refused.applies, 0);
        let retried = step(refused, start, "");
        assert_eq!(retried.phase, "running");
        // The bind failure released the guard, so the retry acquires it again
        // rather than reusing a parked one.
        assert_eq!(retried.lock_acquires, refused.lock_acquires + 1);
    }
}
