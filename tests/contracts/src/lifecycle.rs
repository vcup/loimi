//! Bounded LAN service lifecycle. Only oracle successors enter the BFS frontier.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
type Text = &'static str;
const DEPTH: usize = 4;
const FF: Text = "forwarding_foreign";
const SIBLING: Text = "foreign:lease";
const FOREIGN: [Text; 3] = ["foreign", "foreign:other", SIBLING];
const LOADS: [Text; 4] = ["disabled", "absent", "ok", "corrupt"];
const MUTANTS: &[Text] = &[
    "nat-after-bind",
    "bind-failure-keeps-nat",
    "bind-failure-cleanup-hidden",
    "stop-duplicate-effects",
    "stop-claims-stopped-while-owning",
    "stop-skips-nat-release",
    "status-claims-running-on-disabled",
    "status-writes-phase",
    "foreign-table-adopted",
    "foreign-cidr-adopted",
    "foreign-lease-adopted",
    "cross-slice-stop-deletes-table",
    "same-cidr-stop-deletes-table",
    "same-cidr-sibling-reported-stopped",
    "start-twice-second-apply",
    "start-ignores-book-failure",
    "nat-readback-failure-success",
    "lifecycle-start-during-in-flight",
    "lifecycle-stop-during-in-flight",
    "stop-rewrites-forwarding-not-owned",
    "forwarding-claimed-without-table",
    "baseline-overwritten-by-adoption",
    "baseline-restore-from-transient-observation",
    "baseline-kept-after-release",
    "baseline-released-without-table",
    "restart-claims-stopped-while-owning",
    "stopped-owned-table-reported-stopped",
    "stopped-foreign-table-reported-stopped",
    "inherited-table-not-released-by-stop",
    "stopped-baseline-debt-reported-stopped",
    "inherited-baseline-not-released-by-stop",
    "foreign-forwarding-adopted",
    "lock-second-owner-adopted",
    "lock-refusal-records-side-effects",
    "lock-released-while-owning",
    "lock-kept-after-confirmed-unwind",
    "lock-not-reused-by-retry",
];
const RULES: &[Text] = &[
    "nat_is_owned_before_any_bind",
    "bind_failure_releases_the_owned_table",
    "bind_failure_cleanup_failure_is_named",
    "start_never_ends_in_stopped",
    "corrupt_book_stops_the_start_before_nat",
    "nat_readback_failure_is_rolled_back",
    "unreadable_observation_is_recovery",
    "foreign_table_is_never_adopted_or_deleted",
    "cross_slice_stop_never_deletes_foreign_table",
    "cross_slice_same_cidr_stop_never_deletes_foreign_table",
    "cross_slice_same_cidr_stop_is_never_stopped",
    "stopped_foreign_table_is_recovery",
    "running_requires_owned_nat_sockets_and_book",
    "start_twice_is_a_no_op",
    "stop_releases_sockets_book_and_nat",
    "duplicate_stop_has_no_effects",
    "stop_incomplete_is_recovery_never_stopped",
    "stopped_owned_table_is_recovery",
    "stopped_baseline_debt_is_recovery",
    "stopped_holds_no_sockets_or_book",
    "status_never_claims_stopped_while_owning",
    "status_is_read_only",
    "status_never_claims_running_without_an_owned_table",
    "running_without_enabled_forwarding_is_recovery",
    "in_flight_calls_are_refused_without_effects",
    "in_flight_is_never_reported_running",
    "start_entry_owns_nothing_yet",
    "stop_entry_releases_nothing_yet",
    "remove_never_writes_an_unowned_forwarding",
    "remove_restores_persisted_baseline",
    "baseline_not_overwritten_by_adoption",
    "baseline_deleted_when_ownership_ends",
    "baseline_deleted_only_with_a_restore",
    "forwarding_is_claimed_only_with_the_owned_table",
    "external_forwarding_is_never_claimed_as_ours",
    "second_owner_refused",
    "refused_start_owns_nothing",
    "lock_follows_possession",
    "confirmed_stop_releases_the_lock",
    "incomplete_stop_keeps_the_lock",
    "running_holds_the_lock",
    "retry_reuses_a_parked_guard",
    "lock_acquisition_precedes_ownership",
    "differential_disabled",
];
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct State {
    phase: Text,
    state_word: Text,
    reason: Text,
    nat: Text,
    forwarding: Text,
    forwarding_before: Option<Text>,
    baseline: Option<Text>,
    record_owner: Text,
    forwarding_claim: Text,
    bound: bool,
    book: bool,
    applies: u8,
    removes: u8,
    binds: u8,
    unbinds: u8,
    reads: u8,
    refusals: u8,
    lock: Text,
    lock_acquires: u8,
    lock_refusals: u8,
    lock_refused: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            phase: "stopped",
            state_word: "已停用",
            reason: "lan_disabled",
            nat: "absent",
            forwarding: "0",
            forwarding_before: None,
            baseline: None,
            record_owner: "absent",
            forwarding_claim: "none",
            bound: false,
            book: false,
            applies: 0,
            removes: 0,
            binds: 0,
            unbinds: 0,
            reads: 0,
            refusals: 0,
            lock: "free",
            lock_acquires: 0,
            lock_refusals: 0,
            lock_refused: false,
        }
    }
}
impl State {
    fn json(self) -> Value {
        json!({"phase":self.phase,"state_word":self.state_word,"reason":self.reason,"nat":self.nat,"forwarding":self.forwarding,"forwarding_before":self.forwarding_before,"baseline":self.baseline,"record_owner":self.record_owner,"forwarding_claim":self.forwarding_claim,"bound":self.bound,"book":self.book,"applies":self.applies,"removes":self.removes,"binds":self.binds,"unbinds":self.unbinds,"reads":self.reads,"refusals":self.refusals,"lock":self.lock,"lock_acquires":self.lock_acquires,"lock_refusals":self.lock_refusals,"lock_refused":self.lock_refused})
    }
    fn refuse(self) -> Self {
        Self {
            refusals: self.refusals + 1,
            ..self
        }
    }
    fn recovery(self, reason: Text) -> Self {
        Self {
            phase: "needs_recovery",
            state_word: "需恢复",
            reason,
            ..self
        }
    }
    fn resources(self) -> Self {
        Self {
            lock: "free",
            reads: 0,
            refusals: 0,
            lock_acquires: 0,
            lock_refusals: 0,
            lock_refused: false,
            ..self
        }
    }
    fn effects(self) -> Self {
        Self {
            lock: self.lock,
            ..self.resources()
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
    observed: Text,
    forwarding: Text,
    value: Text,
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
            ("observed", self.observed),
            ("forwarding", self.forwarding),
            ("value", self.value),
        ] {
            if !x.is_empty() {
                v[k] = json!(x)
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
    fn prior(self) -> Text {
        self.nat.split_once(':').unwrap().1
    }
    fn failure(self) -> bool {
        matches!(self.nat, "readback:0" | "readback:1" | "command:0")
    }
}
fn events() -> Vec<Event> {
    let mut out = Vec::new();
    let empty = Event::default();
    let starts = |kind| {
        let mut v = Vec::new();
        for load in LOADS {
            for nat in [
                "ok:0",
                "ok:1",
                "foreign",
                "foreign:other",
                SIBLING,
                "readback:0",
                "readback:1",
                "command:0",
                FF,
            ] {
                for bind in ["ok", "bind_failed"] {
                    for cleanup in ["ok", "fail"] {
                        v.push(Event {
                            kind,
                            load,
                            nat,
                            bind,
                            cleanup,
                            ..empty
                        })
                    }
                }
            }
        }
        v
    };
    out.extend(starts("start"));
    for load in ["absent", "corrupt"] {
        for acquire in ["held", "unopenable"] {
            out.push(Event {
                kind: "start",
                load,
                acquire,
                nat: "ok:0",
                bind: "ok",
                cleanup: "ok",
                ..empty
            })
        }
    }
    for load in LOADS {
        out.push(Event {
            kind: "start_begin",
            load,
            ..empty
        })
    }
    out.push(Event {
        kind: "start_begin",
        load: "absent",
        acquire: "held",
        ..empty
    });
    out.extend(starts("start_finish"));
    for kind in ["stop", "stop_begin", "stop_finish"] {
        if kind == "stop_begin" {
            out.push(Event { kind, ..empty });
            continue;
        }
        for unbind in ["ok", "stop_failed"] {
            for remove in ["ok", "foreign", "foreign:other", SIBLING, "readback", FF] {
                out.push(Event {
                    kind,
                    unbind,
                    remove,
                    ..empty
                })
            }
        }
    }
    let observations = [
        "owned",
        "foreign",
        "foreign:other",
        SIBLING,
        "absent",
        "unreadable",
        FF,
    ];
    for observed in observations {
        out.push(Event {
            kind: "status",
            observed,
            ..empty
        })
    }
    for nat in observations {
        for forwarding in ["0", "1"] {
            out.push(Event {
                kind: "restart",
                nat,
                forwarding,
                ..empty
            })
        }
    }
    for value in ["0", "1"] {
        out.push(Event {
            kind: "external_forwarding",
            value,
            ..empty
        })
    }
    for kind in [
        "lock_acquire",
        "lock_release",
        "lock_holder_exits",
        "lock_holder_appears",
    ] {
        out.push(Event { kind, ..empty })
    }
    out
}
fn claim(v: Text) -> Text {
    if v == "1" { "external" } else { "none" }
}
fn word(phase: Text) -> Text {
    match phase {
        "stopped" => "已停用",
        "running" => "运行中",
        _ => "需恢复",
    }
}
fn drift(n: Text) -> Text {
    match n {
        "foreign" => "nat_drift: foreign",
        "foreign:lease" => "nat_drift: foreign:lease",
        "foreign:other" => "nat_drift: foreign:other",
        "absent" => "nat_drift: absent",
        FF => "nat_drift: forwarding_foreign",
        _ => unreachable!(),
    }
}
const PENDING: Text = "nat_residual: forwarding_restore_pending";
const RESIDUE: Text = "nat_residual: nat_foreign_table_present";
const NO_FORWARD: Text = "nat_drift: nat_table_present_without_forwarding";
fn stopped(s: State, fallback: Text) -> State {
    let reason = match s.nat {
        "owned" => "nat_drift: owned",
        "unreadable" => "forwarding_unreadable",
        n if FOREIGN.contains(&n) => RESIDUE,
        _ if s.record_owner == "foreign" => "nat_residual: forwarding_foreign",
        _ if s.baseline.is_some() => PENDING,
        _ => fallback,
    };
    State {
        phase: "stopped",
        state_word: if reason == fallback {
            "已停用"
        } else {
            "需恢复"
        },
        reason,
        ..s
    }
}
fn restart(s: State, e: Event) -> State {
    stopped(
        State {
            nat: e.nat,
            forwarding: e.forwarding,
            baseline: s.baseline,
            record_owner: s.record_owner,
            forwarding_claim: claim(e.forwarding),
            ..State::default()
        },
        "lan_disabled",
    )
}
// Contract: compose entry and completion even for atomic calls.
fn oracle(s: State, e: Event) -> State {
    match e.kind {
        "restart" => restart(s, e),
        "external_forwarding" => State {
            forwarding: e.value,
            forwarding_claim: claim(e.value),
            ..s
        },
        "status" => {
            let n = e.observed;
            let read = State {
                nat: n,
                reads: s.reads + 1,
                ..s
            };
            let reason = match (s.phase, n) {
                (_, "unreadable") => Some("forwarding_unreadable"),
                ("stopped", "owned") => Some("nat_drift: owned"),
                ("stopped", n) if FOREIGN.contains(&n) => Some(RESIDUE),
                ("stopped", _) if s.baseline.is_some() => Some(PENDING),
                _ => None,
            };
            if let Some(reason) = reason {
                return State {
                    state_word: "需恢复",
                    reason,
                    ..read
                };
            }
            let forwarding_claim = if n == "owned" && s.forwarding == "1" {
                "us"
            } else {
                claim(s.forwarding)
            };
            let (state_word, reason) = match (s.phase, n, s.forwarding) {
                ("running", "owned", "0") => ("需恢复", NO_FORWARD),
                ("running", n, _) if n != "owned" => ("需恢复", drift(n)),
                _ => (word(s.phase), s.reason),
            };
            State {
                state_word,
                reason,
                forwarding_claim,
                ..read
            }
        }
        "lock_acquire" if s.lock == "free" => State { lock: "ours", ..s },
        "lock_release" if s.lock == "ours" && matches!(s.phase, "stopped" | "needs_recovery") => {
            State { lock: "free", ..s }
        }
        "lock_holder_appears" if s.lock == "free" => State { lock: "other", ..s },
        "lock_holder_exits" if s.lock == "other" => State { lock: "free", ..s },
        "start" | "start_begin" => {
            if e.load == "disabled" {
                return s;
            }
            if matches!(s.phase, "running" | "starting" | "stopping") {
                return s.refuse();
            }
            if s.lock != "ours" && (s.lock == "other" || !e.acquire.is_empty()) {
                return State {
                    lock: if e.acquire == "held" { "other" } else { s.lock },
                    lock_refusals: s.lock_refusals + 1,
                    lock_refused: true,
                    ..s
                };
            }
            let entered = State {
                phase: "starting",
                state_word: "需恢复",
                reason: "lan_starting",
                lock: "ours",
                lock_acquires: s.lock_acquires + 1,
                lock_refused: false,
                ..s
            };
            if e.kind == "start" {
                start_rule(entered, e)
            } else {
                entered
            }
        }
        "start_finish" if s.phase == "starting" => start_rule(s, e),
        "start_finish" => s.refuse(),
        "stop" | "stop_begin" => {
            if s.phase == "stopping" {
                return s.refuse();
            }
            if s.phase == "stopped" && s.nat != "owned" {
                if s.record_owner == "foreign" {
                    return s;
                }
                if s.baseline.is_none() {
                    return State {
                        lock: if s.lock == "ours" { "free" } else { s.lock },
                        ..s
                    };
                }
            }
            let entered = State {
                phase: "stopping",
                state_word: "需恢复",
                reason: "lan_stopping",
                ..s
            };
            if e.kind == "stop" {
                stop_rule(entered, e)
            } else {
                entered
            }
        }
        "stop_finish" if s.phase == "stopping" => stop_rule(s, e),
        "stop_finish" => s.refuse(),
        _ => s,
    }
}
fn start_rule(s: State, e: Event) -> State {
    let released = State { lock: "free", ..s };
    if e.load == "corrupt" {
        return released.recovery("lease_corrupt");
    }
    if FOREIGN.contains(&e.nat) {
        return State {
            nat: e.nat,
            forwarding_claim: claim(s.forwarding),
            ..released.recovery("nat_foreign_table")
        };
    }
    if e.nat == FF || (!e.failure() && s.record_owner == "foreign") {
        return State {
            forwarding_claim: claim(s.forwarding),
            ..s.recovery(FF)
        };
    }
    let before = e.prior();
    let baseline = s.baseline.or(Some(before));
    let applies = s.applies + 1;
    if e.failure() || (e.bind == "bind_failed" && e.cleanup == "ok") {
        let restored = s.baseline.unwrap_or(before);
        let (reason, applies, removes) = if e.failure() {
            ("nat_readback", s.applies, s.removes)
        } else {
            ("bind_failed_after_nat_rollback", applies, s.removes + 1)
        };
        return State {
            nat: "absent",
            forwarding: restored,
            record_owner: if s.baseline.is_some() {
                "ours"
            } else {
                "absent"
            },
            forwarding_claim: claim(restored),
            applies,
            removes,
            ..released.recovery(reason)
        };
    }
    let owned = State {
        nat: "owned",
        forwarding: "1",
        forwarding_claim: "us",
        applies,
        lock: "ours",
        record_owner: "ours",
        baseline,
        ..s
    };
    if e.bind == "bind_failed" {
        return owned.recovery("bind_failed_and_nat_cleanup_failed");
    }
    State {
        phase: "running",
        state_word: "运行中",
        reason: "lan_running",
        forwarding_before: Some(before),
        bound: true,
        book: true,
        binds: s.binds + 1,
        ..owned
    }
}
fn stop_rule(s: State, e: Event) -> State {
    let drop_table = e.remove == "ok" && s.nat == "owned";
    let restore = e.remove == "ok" && s.baseline.is_some() && s.record_owner == "ours";
    let forwarding = if restore {
        s.baseline.unwrap()
    } else {
        s.forwarding
    };
    let released = State {
        nat: if drop_table { "absent" } else { s.nat },
        forwarding,
        forwarding_claim: if restore || drop_table {
            claim(forwarding)
        } else {
            s.forwarding_claim
        },
        baseline: if restore { None } else { s.baseline },
        record_owner: if restore { "absent" } else { s.record_owner },
        removes: s.removes + u8::from(drop_table),
        bound: false,
        book: false,
        unbinds: s.unbinds + 1,
        ..s
    };
    if e.unbind == "ok" && e.remove == "ok" {
        stopped(
            State {
                lock: "free",
                ..released
            },
            "lan_stopped",
        )
    } else {
        State {
            lock: "ours",
            ..released.recovery("lan_stop_incomplete")
        }
    }
}
// Executor: mutate local resources in acquisition order. Only this side sees defects.
fn step(mut s: State, e: Event, m: Text) -> State {
    match e.kind {
        "restart" => {
            s = restart(s, e);
            if m == "restart-claims-stopped-while-owning" && s.nat == "owned" {
                s.state_word = "已停用";
                s.reason = "lan_disabled"
            }
        }
        "external_forwarding" => {
            s.forwarding = e.value;
            s.forwarding_claim = if m == "forwarding-claimed-without-table" && e.value == "1" {
                "us"
            } else {
                claim(e.value)
            }
        }
        "status" => {
            s.reads += 1;
            let n = e.observed;
            if m == "status-writes-phase" && s.phase == "needs_recovery" && n == "owned" {
                s.phase = "running";
                s.state_word = "运行中";
                s.reason = "lan_running";
                return s;
            }
            if m == "status-claims-running-on-disabled" {
                s.state_word = if n == "owned" {
                    "运行中"
                } else {
                    word(s.phase)
                };
                return s;
            }
            let old_reason = s.reason;
            s.nat = n;
            s.state_word = "需恢复";
            if n == "unreadable" {
                s.reason = "forwarding_unreadable";
                return s;
            }
            if s.phase == "stopped" {
                let defect = if n == "owned" {
                    s.reason = "nat_drift: owned";
                    m == "stopped-owned-table-reported-stopped"
                } else if FOREIGN.contains(&n) {
                    s.reason = RESIDUE;
                    m == "stopped-foreign-table-reported-stopped"
                        || (m == "same-cidr-sibling-reported-stopped" && n == SIBLING)
                } else if s.baseline.is_some() {
                    s.reason = PENDING;
                    m == "stopped-baseline-debt-reported-stopped"
                } else {
                    s.state_word = "已停用";
                    s.forwarding_claim = claim(s.forwarding);
                    return s;
                };
                if defect {
                    s.state_word = "已停用";
                    s.reason = old_reason;
                }
                return s;
            }
            s.forwarding_claim = claim(s.forwarding);
            if n == "owned" && s.forwarding == "1" {
                s.forwarding_claim = "us"
            }
            if s.phase == "running" {
                if n != "owned" {
                    s.reason = drift(n)
                } else if s.forwarding != "1" {
                    s.reason = NO_FORWARD
                } else {
                    s.state_word = "运行中"
                }
            }
        }
        "lock_acquire" if s.lock == "free" => s.lock = "ours",
        "lock_release"
            if s.lock == "ours" && !matches!(s.phase, "starting" | "stopping" | "running") =>
        {
            s.lock = "free"
        }
        "lock_holder_appears" if s.lock == "free" => s.lock = "other",
        "lock_holder_exits" if s.lock == "other" => s.lock = "free",
        "start" | "start_begin" => {
            if e.load == "disabled" {
                return s;
            }
            if s.phase == "running" && m == "start-twice-second-apply" {
                return adopted(s);
            }
            if matches!(s.phase, "starting" | "stopping" | "running")
                && m != "lifecycle-start-during-in-flight"
            {
                return s.refuse();
            }
            if m == "lock-second-owner-adopted" {
                s.lock = "ours";
                s.lock_acquires += 1;
                return adopted(s);
            }
            if s.lock != "ours" {
                let held = s.lock == "other" || e.acquire == "held";
                if held || e.acquire == "unopenable" {
                    s.lock_refused = true;
                    s.lock_refusals += 1;
                    if held {
                        s.lock = "other";
                        if m == "lock-refusal-records-side-effects" {
                            s.nat = "owned";
                            s.forwarding = "1";
                            s.forwarding_claim = "us";
                            s.applies += 1
                        }
                    }
                    return s;
                }
            }
            s.lock = "ours";
            s.lock_acquires += 1;
            s.lock_refused = false;
            if e.kind == "start_begin" {
                s.phase = "starting";
                s.state_word = "需恢复";
                s.reason = "lan_starting";
                return s;
            }
            if m == "nat-after-bind" {
                if e.bind != "ok" {
                    return s.recovery("bind_failed_after_nat_rollback");
                }
                s.phase = "running";
                s.state_word = "运行中";
                s.reason = "lan_running";
                s.bound = true;
                s.book = true;
                s.binds += 1;
                return s;
            }
            s.phase = "starting";
            return finish_start(s, e, m);
        }
        "start_finish" => {
            if s.phase != "starting" && m != "lifecycle-start-during-in-flight" {
                return s.refuse();
            }
            s.phase = "starting";
            return finish_start(s, e, m);
        }
        "stop" | "stop_begin" | "stop_finish" => {
            if e.kind != "stop_finish"
                && s.phase == "stopped"
                && s.nat != "owned"
                && (s.record_owner == "foreign" || s.baseline.is_none())
            {
                if e.kind == "stop" && m == "stop-duplicate-effects" {
                    s.unbinds += 1;
                    s.removes += 1
                } else if s.lock == "ours" && m != "lock-kept-after-confirmed-unwind" {
                    s.lock = "free"
                }
                return s;
            }
            if (e.kind == "stop_finish") != (s.phase == "stopping")
                && m != "lifecycle-stop-during-in-flight"
            {
                return s.refuse();
            }
            s.phase = "stopping";
            if e.kind == "stop_begin" {
                s.reason = "lan_stopping";
                s.state_word = "需恢复"
            } else {
                return finish_stop(s, e, m);
            }
        }
        _ => {}
    }
    s
}
fn adopted(s: State) -> State {
    State {
        phase: "running",
        state_word: "运行中",
        reason: "lan_running",
        nat: "owned",
        forwarding: "1",
        forwarding_claim: "us",
        bound: true,
        book: true,
        applies: s.applies + 1,
        binds: s.binds + 1,
        ..s
    }
}
fn finish_start(mut s: State, e: Event, m: Text) -> State {
    let free = if m == "lock-kept-after-confirmed-unwind" {
        "ours"
    } else {
        "free"
    };
    if e.load == "corrupt" && m != "start-ignores-book-failure" {
        s.lock = free;
        return s.recovery("lease_corrupt");
    }
    if FOREIGN.contains(&e.nat) {
        if m == "foreign-table-adopted" {
            s.baseline = Some("1");
            return adopted(s);
        }
        if (m == "foreign-cidr-adopted" && e.nat == "foreign:other")
            || (m == "foreign-lease-adopted" && e.nat == SIBLING)
        {
            s.baseline.get_or_insert(s.forwarding);
            return adopted(s);
        }
        s.lock = free;
        s.nat = e.nat;
        s.forwarding_claim = claim(s.forwarding);
        return s.recovery("nat_foreign_table");
    }
    if e.failure() {
        if m == "nat-readback-failure-success" {
            return adopted(s);
        }
        return rollback(s, e, m, free).recovery("nat_readback");
    }
    if e.nat == FF || s.record_owner == "foreign" {
        if e.nat == FF && m == "foreign-forwarding-adopted" {
            s.baseline = Some(s.forwarding);
            s.record_owner = "ours";
            s.lock = "ours";
            return adopted(s);
        }
        s.forwarding_claim = claim(s.forwarding);
        return s.recovery(FF);
    }
    if e.bind == "bind_failed" {
        s.applies += 1;
        if e.cleanup == "ok" {
            if m != "bind-failure-keeps-nat" {
                s.removes += 1;
                s = rollback(s, e, m, free)
            }
            return s.recovery("bind_failed_after_nat_rollback");
        }
        if m == "bind-failure-cleanup-hidden" {
            s.nat = "absent";
            s.forwarding = e.prior();
            s.forwarding_claim = claim(s.forwarding);
            return s.recovery("bind_failed");
        }
        s.nat = "owned";
        s.forwarding = "1";
        s.forwarding_claim = "us";
        s.record_owner = "ours";
        s.baseline.get_or_insert(e.prior());
        return s.recovery("bind_failed_and_nat_cleanup_failed");
    }
    s.lock = match m {
        "lock-released-while-owning" => "free",
        "lock-not-reused-by-retry" if s.lock_acquires > 0 => "other",
        _ => "ours",
    };
    s.forwarding_before = Some(e.prior());
    if s.baseline.is_none() || m == "baseline-overwritten-by-adoption" {
        s.baseline = s.forwarding_before
    }
    s.record_owner = "ours";
    adopted(s)
}
fn rollback(mut s: State, e: Event, m: Text, lock: Text) -> State {
    s.lock = lock;
    s.nat = "absent";
    s.forwarding = if m == "baseline-restore-from-transient-observation" {
        e.prior()
    } else {
        s.baseline.unwrap_or(e.prior())
    };
    s.record_owner = if s.baseline.is_some() {
        "ours"
    } else {
        "absent"
    };
    s.forwarding_claim = claim(s.forwarding);
    s
}
fn finish_stop(mut s: State, e: Event, m: Text) -> State {
    s.unbinds += 1;
    s.bound = false;
    s.book = false;
    let ok = e.remove == "ok" && m != "stop-skips-nat-release";
    let owned = s.nat == "owned";
    let debt = !owned && s.baseline.is_some();
    let leaked = match m {
        "inherited-table-not-released-by-stop" => owned,
        "inherited-baseline-not-released-by-stop" => debt,
        "baseline-released-without-table" if debt && ok => {
            s.baseline = None;
            true
        }
        "cross-slice-stop-deletes-table" | "same-cidr-stop-deletes-table"
            if ok
                && FOREIGN.contains(&s.nat)
                && (s.nat == SIBLING || m == "cross-slice-stop-deletes-table") =>
        {
            s.nat = "absent";
            s.removes += 1;
            true
        }
        _ => false,
    };
    if leaked {
        return State {
            phase: "stopped",
            state_word: "已停用",
            reason: "lan_stopped",
            lock: "free",
            ..s
        };
    }
    if ok {
        if owned {
            s.nat = "absent";
            s.removes += 1
        }
        let write = (s.baseline.is_some() && s.record_owner == "ours")
            || m == "stop-rewrites-forwarding-not-owned";
        if write {
            s.forwarding = if m == "baseline-restore-from-transient-observation" {
                s.forwarding_before
            } else {
                s.baseline
            }
            .unwrap_or("0");
            if m != "baseline-kept-after-release" {
                s.baseline = None
            }
            s.record_owner = "absent"
        }
        if write || owned {
            s.forwarding_claim = claim(s.forwarding)
        }
    }
    if (ok && e.unbind == "ok") || m == "stop-claims-stopped-while-owning" {
        s.lock = if m == "lock-kept-after-confirmed-unwind" {
            "ours"
        } else {
            "free"
        };
        return stopped(s, "lan_stopped");
    }
    s.lock = if m == "lock-released-while-owning" {
        "free"
    } else {
        "ours"
    };
    s.recovery("lan_stop_incomplete")
}
fn violations(b: &State, e: Event, a: &State) -> Vec<Text> {
    let mut out = Vec::new();
    let mut fail = |yes: bool, name: Text| {
        if yes {
            out.push(name)
        }
    };
    let k = e.kind;
    if k.starts_with("lock_") {
        return out;
    }
    if a.refusals > b.refusals {
        fail(
            a.effects() != b.effects() || a.refusals != b.refusals + 1,
            "in_flight_calls_are_refused_without_effects",
        );
        return out;
    }
    let debt = a.baseline.is_some();
    let stopped = a.phase == "stopped";
    let clean = a.state_word != "需恢复";
    let owned = a.nat == "owned";
    let us = a.forwarding_claim == "us";
    let running = a.state_word == "运行中";
    if k == "status" {
        fail(
            e.observed == "unreadable" && (clean || !a.reason.contains("unreadable")),
            "unreadable_observation_is_recovery",
        );
        fail(
            (
                a.phase,
                a.forwarding,
                a.bound,
                a.book,
                a.applies,
                a.removes,
                a.binds,
                a.unbinds,
                a.baseline,
            ) != (
                b.phase,
                b.forwarding,
                b.bound,
                b.book,
                b.applies,
                b.removes,
                b.binds,
                b.unbinds,
                b.baseline,
            ),
            "status_is_read_only",
        );
        fail(
            running && (a.phase != "running" || e.observed != "owned"),
            "status_never_claims_running_without_an_owned_table",
        );
        fail(
            running && b.forwarding != "1",
            "running_without_enabled_forwarding_is_recovery",
        );
        fail(
            e.observed == "owned" && a.state_word == "已停用",
            "status_never_claims_stopped_while_owning",
        );
        fail(stopped && owned && clean, "stopped_owned_table_is_recovery");
        fail(
            stopped && debt && clean,
            "stopped_baseline_debt_is_recovery",
        );
        return out;
    }
    if k == "restart" {
        fail(
            a.baseline != b.baseline,
            "baseline_not_overwritten_by_adoption",
        );
        fail(owned && clean, "stopped_owned_table_is_recovery");
        fail(
            FOREIGN.contains(&a.nat) && clean,
            "stopped_foreign_table_is_recovery",
        );
        fail(a.bound || a.book, "stopped_holds_no_sockets_or_book");
        fail(!stopped, "start_never_ends_in_stopped");
        fail(us, "forwarding_is_claimed_only_with_the_owned_table");
        fail(debt && clean, "stopped_baseline_debt_is_recovery");
        return out;
    }
    let refused = a.lock_refusals > b.lock_refusals;
    let start = e.start() || k == "start_begin";
    let stop = e.stop() || k == "stop_begin";
    let busy = matches!(b.phase, "starting" | "stopping");
    let apply = e.start()
        && e.load != "disabled"
        && !refused
        && !busy
        && b.phase != "running"
        && b.record_owner != "foreign";
    fail(
        a.bound && !b.bound && (!owned || a.applies <= b.applies),
        "nat_is_owned_before_any_bind",
    );
    if apply && e.bind == "bind_failed" && e.nat.starts_with("ok:") && e.load != "corrupt" {
        fail(
            e.cleanup == "ok" && owned,
            "bind_failure_releases_the_owned_table",
        );
        if e.cleanup == "fail" {
            fail(
                clean || !a.reason.contains("nat_cleanup_failed"),
                "bind_failure_cleanup_failure_is_named",
            );
            fail(a.nat == "absent", "bind_failure_cleanup_failure_is_named")
        }
    }
    fail(
        apply && stopped && b.phase == "stopped",
        "start_never_ends_in_stopped",
    );
    if apply && e.load == "corrupt" {
        fail(
            a.applies != b.applies || a.binds != b.binds,
            "corrupt_book_stops_the_start_before_nat",
        );
        fail(a.nat != b.nat, "corrupt_book_stops_the_start_before_nat")
    }
    if apply && e.load != "corrupt" {
        if e.failure() {
            fail(
                owned || a.forwarding != b.baseline.unwrap_or(e.prior()),
                "nat_readback_failure_is_rolled_back",
            )
        }
        if FOREIGN.contains(&e.nat) {
            fail(
                a.nat != e.nat
                    || a.removes != b.removes
                    || a.forwarding != b.forwarding
                    || a.applies != b.applies
                    || a.baseline != b.baseline
                    || a.binds != b.binds
                    || a.bound
                    || a.book,
                "foreign_table_is_never_adopted_or_deleted",
            )
        }
    }
    if e.stop() && FOREIGN.contains(&b.nat) {
        let deleted = a.removes != b.removes || a.nat != b.nat;
        fail(deleted, "cross_slice_stop_never_deletes_foreign_table");
        if b.nat == SIBLING {
            fail(
                deleted,
                "cross_slice_same_cidr_stop_never_deletes_foreign_table",
            );
            fail(
                a.state_word == "已停用",
                "cross_slice_same_cidr_stop_is_never_stopped",
            )
        }
    }
    fail(
        a.phase == "running"
            && b.phase != "running"
            && a.applies > b.applies
            && !(owned && a.bound && a.book),
        "running_requires_owned_nat_sockets_and_book",
    );
    fail(
        start && b.phase == "running" && a.effects() != b.effects(),
        "start_twice_is_a_no_op",
    );
    if e.stop() && b.phase != "stopped" {
        fail(a.book, "stop_releases_sockets_book_and_nat");
        fail(a.bound, "stop_releases_sockets_book_and_nat");
        fail(
            b.nat == "owned" && e.remove == "ok" && a.nat != "absent",
            "stop_releases_sockets_book_and_nat",
        )
    }
    fail(
        matches!(k, "stop" | "stop_begin")
            && b.phase == "stopped"
            && b.nat != "owned"
            && b.baseline.is_none()
            && a.resources() != b.resources(),
        "duplicate_stop_has_no_effects",
    );
    fail(
        k == "stop_finish"
            && b.phase != "stopped"
            && (e.unbind != "ok" || e.remove != "ok")
            && a.phase != "needs_recovery",
        "stop_incomplete_is_recovery_never_stopped",
    );
    if stopped {
        fail(a.bound || a.book, "stopped_holds_no_sockets_or_book");
        fail(owned && clean, "stopped_owned_table_is_recovery");
        fail(
            owned && a.reason == "lan_stopped",
            "stopped_owned_table_is_recovery",
        );
        fail(
            FOREIGN.contains(&a.nat) && clean,
            "stopped_foreign_table_is_recovery",
        );
        fail(debt && clean, "stopped_baseline_debt_is_recovery")
    }
    if refused && start {
        fail(
            (
                a.nat,
                a.forwarding,
                a.forwarding_claim,
                a.applies,
                a.binds,
                a.bound,
                a.book,
                a.removes,
            ) != (
                b.nat,
                b.forwarding,
                b.forwarding_claim,
                b.applies,
                b.binds,
                b.bound,
                b.book,
                b.removes,
            ),
            "refused_start_owns_nothing",
        );
        fail(
            b.lock == "other" && a.lock != "other",
            "second_owner_refused",
        );
        fail(a.lock == "ours" && b.lock != "ours", "second_owner_refused");
        return out;
    }
    fail(
        e.stop() && owned && a.phase == "needs_recovery" && a.lock != "ours",
        "lock_follows_possession",
    );
    fail(
        a.phase == "running" && a.lock != "ours",
        "running_holds_the_lock",
    );
    fail(
        k == "stop_finish" && a.phase == "needs_recovery" && a.lock != "ours" && b.lock == "ours",
        "incomplete_stop_keeps_the_lock",
    );
    fail(
        e.stop() && stopped && b.lock == "ours" && b.phase != "stopped" && a.lock != "free",
        "confirmed_stop_releases_the_lock",
    );
    fail(
        start
            && b.lock == "ours"
            && matches!(b.phase, "stopped" | "needs_recovery")
            && e.load != "disabled"
            && a.phase == "starting"
            && a.lock != "ours",
        "retry_reuses_a_parked_guard",
    );
    fail(
        a.lock == "ours" && b.lock != "ours" && a.bound && !b.bound && a.applies == b.applies,
        "lock_acquisition_precedes_ownership",
    );
    let finishing = matches!(
        (k, b.phase),
        ("start_finish", "starting") | ("stop_finish", "stopping")
    );
    if (start || stop)
        && busy
        && !finishing
        && e.load != "disabled"
        && (!stop || b.phase == "stopping")
    {
        fail(
            a.refusals != b.refusals + 1 || a.effects() != b.effects(),
            "in_flight_calls_are_refused_without_effects",
        )
    }
    fail(
        matches!(a.phase, "starting" | "stopping") && clean,
        "in_flight_is_never_reported_running",
    );
    if k == "start_begin" && !busy && e.load != "disabled" {
        fail(
            a.phase != "starting"
                || a.applies != b.applies
                || a.binds != b.binds
                || a.bound
                || a.book
                || a.nat != b.nat,
            "start_entry_owns_nothing_yet",
        )
    }
    if k == "stop_begin" && b.phase != "stopped" && !busy {
        fail(
            a.phase != "stopping"
                || a.bound != b.bound
                || a.book != b.book
                || a.nat != b.nat
                || a.removes != b.removes
                || a.forwarding != b.forwarding,
            "stop_entry_releases_nothing_yet",
        )
    }
    fail(
        e.stop()
            && b.nat != "owned"
            && b.baseline.is_none()
            && (a.forwarding, a.forwarding_claim) != (b.forwarding, b.forwarding_claim),
        "remove_never_writes_an_unowned_forwarding",
    );
    fail(
        (e.start() || e.stop())
            && b.baseline.is_some()
            && a.baseline != b.baseline
            && e.remove != "ok",
        "baseline_not_overwritten_by_adoption",
    );
    if e.start() && b.baseline.is_none() && debt && a.phase == "running" && e.nat.starts_with("ok:")
    {
        fail(
            a.baseline != Some(e.prior()),
            "baseline_not_overwritten_by_adoption",
        )
    }
    if b.baseline.is_some() && b.record_owner == "ours" {
        if e.stop() && e.remove == "ok" {
            if b.nat == "owned" {
                fail(
                    Some(a.forwarding) != b.baseline || us,
                    "remove_restores_persisted_baseline",
                );
                fail(debt, "baseline_deleted_when_ownership_ends")
            }
            fail(
                e.unbind == "ok" && debt,
                "baseline_deleted_when_ownership_ends",
            )
        }
        fail(
            !debt && Some(a.forwarding) != b.baseline,
            "baseline_deleted_only_with_a_restore",
        )
    }
    fail(
        us && (!matches!(a.nat, "owned" | "unreadable") || a.forwarding != "1"),
        "forwarding_is_claimed_only_with_the_owned_table",
    );
    fail(
        k == "external_forwarding" && us,
        "external_forwarding_is_never_claimed_as_ours",
    );
    out
}
fn exercises(m: Text, e: Event) -> bool {
    let k = e.kind;
    match m {
        "nat-after-bind" => e.start(),
        "bind-failure-keeps-nat" => {
            e.start() && e.bind == "bind_failed" && e.nat.starts_with("ok:")
        }
        "bind-failure-cleanup-hidden" => {
            e.start() && e.bind == "bind_failed" && e.cleanup == "fail"
        }
        "stop-duplicate-effects" => matches!(k, "stop" | "stop_begin"),
        "stop-claims-stopped-while-owning" => e.stop() && (e.remove != "ok" || e.unbind != "ok"),
        "stop-skips-nat-release"
        | "stop-rewrites-forwarding-not-owned"
        | "baseline-kept-after-release"
        | "baseline-released-without-table"
        | "inherited-table-not-released-by-stop"
        | "inherited-baseline-not-released-by-stop" => e.stop(),
        "status-claims-running-on-disabled"
        | "status-writes-phase"
        | "same-cidr-sibling-reported-stopped"
        | "stopped-owned-table-reported-stopped"
        | "stopped-foreign-table-reported-stopped"
        | "stopped-baseline-debt-reported-stopped" => k == "status",
        "foreign-table-adopted" | "foreign-cidr-adopted" => e.start() && FOREIGN.contains(&e.nat),
        "foreign-lease-adopted" => e.start() && e.nat == SIBLING,
        "cross-slice-stop-deletes-table" | "same-cidr-stop-deletes-table" => {
            e.stop() && e.remove == "ok"
        }
        "start-twice-second-apply" => k == "start",
        "start-ignores-book-failure" => e.start() && e.load == "corrupt",
        "nat-readback-failure-success" => e.start() && e.failure(),
        "lifecycle-start-during-in-flight" => e.start() || k == "start_begin",
        "lifecycle-stop-during-in-flight" => e.stop() || k == "stop_begin",
        "forwarding-claimed-without-table" => k == "external_forwarding",
        "baseline-overwritten-by-adoption" => e.start() && e.nat.starts_with("ok:"),
        "baseline-restore-from-transient-observation" => e.start() || e.stop(),
        "restart-claims-stopped-while-owning" => k == "restart",
        "foreign-forwarding-adopted" => e.start() && e.nat == FF,
        "lock-second-owner-adopted"
        | "lock-refusal-records-side-effects"
        | "lock-not-reused-by-retry" => matches!(k, "start" | "start_begin"),
        "lock-released-while-owning" => e.stop() || k == "lock_release",
        "lock-kept-after-confirmed-unwind" => e.start() || matches!(k, "stop" | "stop_begin"),
        _ => false,
    }
}
struct Node {
    state: State,
    trace: Vec<Event>,
}
fn reachable(events: &[Event]) -> Vec<Node> {
    let initial = State::default();
    let mut seen = HashSet::from([initial]);
    let mut nodes = vec![Node {
        state: initial,
        trace: vec![],
    }];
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
                self.examples.push(json!({"invariant":name,"trace":node.trace.iter().map(|x|x.json()).collect::<Vec<_>>(),"event":e.json(),"expected":expected.json(),"actual":actual.json()}));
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
    assert_eq!(w.pairs(), nodes.len() * selected.len());
    assert_eq!(
        quick.checks.keys().collect::<BTreeSet<_>>(),
        w.checks.keys().collect()
    );
    crate::same_mutant_verdict(
        m,
        quick.mismatches,
        &quick.examples,
        w.mismatches,
        &w.examples,
    );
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
        .map(|&name| (name, !w.failed.contains(name)))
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
        assert_eq!(r["coverage"]["reachable_states"], 23170);
        assert_eq!(r["coverage"]["event_payloads"], 349);
        assert_eq!(r["coverage"]["state_event_pairs"], 8086330);
        assert_eq!(r["counterexamples"], json!([]));
        let mutants = r["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 37);
        for m in mutants {
            assert_eq!(m["status"], "passed", "{m}");
            let model = &m["models"][0];
            assert_eq!(model["seam_kinds_exercised"], true);
            let witness = &model["counterexamples"][0];
            assert_ne!(witness["expected"], witness["actual"]);
        }
        assert_eq!(r["status"], "passed");
    }
    #[test]
    fn retry_preserves_baseline() {
        let start = Event {
            kind: "start",
            load: "ok",
            nat: "ok:1",
            bind: "ok",
            cleanup: "ok",
            ..Event::default()
        };
        let failed = step(
            State::default(),
            Event {
                nat: "ok:0",
                bind: "bind_failed",
                cleanup: "fail",
                ..start
            },
            "",
        );
        assert_eq!(failed.lock, "ours");
        let retry = step(failed, start, "");
        assert_eq!(retry.baseline, Some("0"));
        assert_ne!(
            retry,
            step(failed, start, "baseline-overwritten-by-adoption")
        );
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
        assert_eq!(
            (released.forwarding, released.baseline, released.lock),
            ("0", None, "free")
        );
    }
}
