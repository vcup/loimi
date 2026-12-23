//! Exhaustive network-operation contract model. No adapter, kernel or file I/O.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
const DEPTH: usize = 10;
type Text = &'static str;
const MUTANTS: &[Text] = &[
    "ack-is-applied",
    "cas-after-write",
    "auto-rollback",
    "lost-response-replay",
    "readback-failure-success",
    "persist-failure-success",
    "compensation-failure-success",
    "rollback-without-reconcile",
    "skip-lock-check",
    "lock-without-cas",
    "idempotency-plan-conflict-ignored",
    "confirm-irreversible-ignored",
    "reconcile-no-convergence",
    "self-lock-allowed",
    "action-mismatch-write",
    "ipv4-add-deletes",
    "ack-unknown-as-success",
    "reconcile-partial-not-returned",
    "reconcile-key-reused",
    "applied-without-observed-filter",
    "ipv4-admin-up-allowed",
    "reconcile-confirm-ignored",
    "plan-irreversibility-stale",
    "observe-failure-as-reversible",
    "reconcile-prescan-vouches-for-peer",
    "unknown-effect-left-running",
];
const INVARIANTS: &[Text] = &[
    "rejected_or_plan_has_no_business_effects",
    "idempotent_replay_changes_record",
    "applied_requires_durable_persistence_and_readback",
    "apply_failure_does_not_revert_persisted_desired",
    "failed_requires_confirmed_compensation",
    "recovery_terminal_must_be_durable",
    "unknown_must_not_claim_new_success",
    "failed_result_persistence_claims_durable_success",
    "failed_accept_persistence_must_stop_before_apply",
    "failed_desired_persistence_must_stop_before_apply",
    "rollback_is_new_durable_desired_revision",
    "rollback_must_not_claim_effects_before_reconcile",
    "contended_lock_has_no_business_effects",
    "submit_requires_owned_lock",
    "durable_commit_releases_lock",
    "cas_read_check_write_window_uses_current_revision",
    "irreversible_apply_requires_confirmation",
    "action_is_declared_and_consistent",
    "write_action_matches_plan",
    "ipv4_add_preserves_existing_addresses",
    "unknown_ack_is_not_success_or_compensation",
    "reconcile_key_is_stable_and_unique_per_operation",
    "partial_reconcile_remains_in_returned_operations",
    "applied_is_filtered_by_later_observation",
    "applied_contains_only_confirmed_explicit_addresses",
    "observed_contains_full_effective_address_set",
    "reconcile_converges_after_confirmed_readback",
    "same_revision_operators_cannot_both_commit",
    "stale_revision_cannot_commit_after_lock_release",
    "unobservable_apply_is_refused_before_any_effect",
    "apply_time_observation_adds_irreversibility",
    "apply_time_observation_never_relaxes_plan_irreversibility",
    "executed_irreversible_points_come_from_the_fresh_plan",
    "apply_time_irreversibility_requires_confirmation",
    "unobservable_per_interface_write_is_a_named_failure",
    "operation_ledger_precedes_side_effects",
    "model_matches_independent_oracle",
    "differential_disabled",
];
macro_rules! vocabulary { ($($id:ident => $name:literal),+ $(,)?)=> {
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash,Default)]
enum Symbol {#[default] Empty,$($id),+}
impl Symbol {fn text(self)->Text{match self{Empty=>"",$($id=>$name),+}}
fn optional(self)->Option<Text>{(self!=Empty).then(||self.text())}}
}}
vocabulary! {
Idle=>"idle",Planned=>"planned",Accepted=>"accepted",Persisted=>"persisted",Applying=>"applying",Applied=>"applied",Failed=>"failed",Unknown=>"unknown",Recovery=>"needs_recovery",Rejected=>"rejected",
Running=>"running",Completed=>"completed",NotStarted=>"not_started",Old=>"old",New=>"new",Partial=>"partial",
Up=>"admin_up",Down=>"admin_down",Add=>"ipv4_add",Replace=>"ipv4_replace",Delete=>"delete", Intent=>"intent",
A=>"operator-a",B=>"operator-b",Key1=>"key-1",Key2=>"key-2",
Begin=>"begin_apply",Lock=>"lock",Unlock=>"unlock",Plan=>"plan",Submit=>"submit",Get=>"get_config",AcceptSave=>"accept_save",DesiredSave=>"desired_save",Readback=>"readback",Compensate=>"compensate",ResultSave=>"result_save",Observe=>"observe",Fresh=>"pre_write_observe",Write=>"write",Replay=>"replay",Rollback=>"rollback",Reconcile=>"reconcile",
OkSave=>"ok",Fail=>"fail",AckUnknown=>"ack_unknown",Consistent=>"consistent",Drift=>"drift",Unobservable=>"unobservable",Observable=>"observable",Clear=>"clear",Irreversible=>"irreversible",
}
use self::Symbol::*;
const PHASES: [Symbol; 10] = [
    Idle, Planned, Accepted, Persisted, Applying, Applied, Failed, Unknown, Recovery, Rejected,
];
const ACTIONS: [Symbol; 4] = [Up, Down, Add, Replace];
const READS: [Symbol; 3] = [Consistent, Drift, Unobservable];
const WRITES: [Symbol; 5] = [OkSave, Fail, Partial, Unknown, AckUnknown];
const REQUESTS: [Symbol; 6] = [Empty, Up, Down, Add, Replace, Delete];
const FLAGS: [bool; 2] = [false, true];
fn addresses(bits: u8) -> Vec<Text> {
    [(1, "existing"), (4, "extra"), (2, "new")]
        .into_iter()
        .filter_map(|(mask, name)| (bits & mask != 0).then_some(name))
        .collect()
}
fn key(id: u8) -> Option<String> {
    (id != 0).then(|| format!("reconcile-if-eth0-op-{id}"))
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
struct Digest(Symbol, u8);
impl Digest {
    fn text(self) -> String {
        match self.0 {
            Empty => String::new(),
            Intent => "intent".into(),
            Rollback => "rollback".into(),
            action => format!("{}@{}", action.text(), self.1),
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
struct Event {
    kind: Symbol,
    owner: Symbol,
    action: Symbol,
    key: Symbol,
    rev: u8,
    admin: Option<bool>,
    valid: bool,
    cas: bool,
    confirm: bool,
    outcome: Symbol,
    addresses: u8,
    irreversible: bool,
    same: bool,
    plan: Digest,
    op: u8,
    initial: Symbol,
    write: Symbol,
    last: Symbol,
    interface: Symbol,
}
impl Event {
    fn new(kind: Symbol) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }
    fn json(self) -> Value {
        let e = self;
        let mut v = match e.kind {
            Begin => json!({}),
            Lock | Unlock => json!({"operator":e.owner.text()}),
            Plan => {
                let mut p = json!({"action":e.action.text(),"key":e.key.optional(),"expected_revision":e.rev});
                if let Some(a) = e.admin {
                    p["admin_up"] = json!(a)
                }
                p
            }
            Submit => {
                json!({"valid":e.valid,"cas_match":e.cas,"operator":e.owner.text(),"action":e.action.optional(),"confirm_irreversible":e.confirm})
            }
            Get => {
                json!({"outcome":e.outcome.text(),"addresses":if e.addresses==6{vec!["new","extra"]}else{addresses(e.addresses)}})
            }
            Fresh => json!({"outcome":e.outcome.text(),"irreversible":e.irreversible}),
            Write => json!({"outcome":e.outcome.text(),"action":e.action.optional()}),
            Replay => json!({"same_input":e.same,"plan":(e.plan.0!=Empty).then(||e.plan.text())}),
            Rollback => json!({"cas_match":e.cas}),
            Reconcile => {
                json!({"key":key(e.op),"initial":e.initial.text(),"write":e.write.text(),"final":e.last.text(),"per_interface":e.interface.text(),"confirm_irreversible":e.confirm})
            }
            _ => json!({"outcome":e.outcome.text()}),
        };
        v["kind"] = json!(e.kind.text());
        v
    }
}
fn events() -> Vec<Event> {
    let mut out = vec![Event::new(Begin)];
    for kind in [Lock, Unlock] {
        for owner in [A, B] {
            out.push(Event {
                owner,
                ..Event::new(kind)
            })
        }
    }
    for action in ACTIONS {
        for key in [Empty, Key1, Key2] {
            for rev in 0..=2 {
                for admin in [None, Some(true), Some(false)] {
                    if admin.is_none() || matches!(action, Add | Replace) {
                        out.push(Event {
                            action,
                            key,
                            rev,
                            admin,
                            ..Event::new(Plan)
                        })
                    }
                }
            }
        }
    }
    for valid in FLAGS {
        for cas in FLAGS {
            for owner in [A, B] {
                for action in REQUESTS {
                    for confirm in FLAGS {
                        out.push(Event {
                            valid,
                            cas,
                            owner,
                            action,
                            confirm,
                            ..Event::new(Submit)
                        })
                    }
                }
            }
        }
    }
    for outcome in READS {
        for addresses in [0, 1, 2, 5, 6] {
            out.push(Event {
                addresses,
                outcome,
                ..Event::new(Get)
            })
        }
    }
    for kind in [
        AcceptSave,
        DesiredSave,
        Readback,
        Compensate,
        ResultSave,
        Observe,
    ] {
        for outcome in if matches!(kind, Readback | Observe) {
            READS
        } else {
            [OkSave, Fail, Unknown]
        } {
            out.push(Event {
                outcome,
                ..Event::new(kind)
            })
        }
    }
    for outcome in [Observable, Unobservable] {
        for irreversible in FLAGS {
            out.push(Event {
                outcome,
                irreversible,
                ..Event::new(Fresh)
            })
        }
    }
    for outcome in WRITES {
        for action in REQUESTS {
            out.push(Event {
                action,
                outcome,
                ..Event::new(Write)
            })
        }
    }
    for same in FLAGS {
        for action in [Empty, Up, Add] {
            out.push(Event {
                same,
                plan: Digest(action, 0),
                ..Event::new(Replay)
            })
        }
    }
    for cas in FLAGS {
        out.push(Event {
            cas,
            ..Event::new(Rollback)
        })
    }
    for op in [0, 1] {
        for initial in READS {
            for write in WRITES {
                for last in READS {
                    for interface in [Clear, Irreversible, Unobservable] {
                        for confirm in FLAGS {
                            out.push(Event {
                                op,
                                initial,
                                write,
                                last,
                                interface,
                                confirm,
                                ..Event::new(Reconcile)
                            })
                        }
                    }
                }
            }
        }
    }
    out
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
struct State {
    phase: Symbol,
    durable: Symbol,
    revision: u8,
    desired: Symbol,
    actual: Symbol,
    persisted: Symbol,
    applied: Symbol,
    effect: Symbol,
    serial: u8,
    op: u8,
    input: Digest,
    saved: bool,
    resume: Symbol,
    compensated: bool,
    reason: Text,
    action: Symbol,
    expected: Option<u8>,
    key: Symbol,
    plan: Digest,
    owner: Symbol,
    preserved: bool,
    irreversible: bool,
    value: Symbol,
    visible: bool,
    explicit: u8,
    observed: u8,
    // The only non-null reconcile event key is op-1; duplicate keys are no-ops.
    record: Option<(u8, Symbol)>,
    observation: Symbol,
    planned: bool,
    executed: bool,
}
impl State {
    fn initial() -> Self {
        Self {
            phase: Idle,
            desired: Old,
            actual: Old,
            persisted: NotStarted,
            applied: NotStarted,
            effect: NotStarted,
            reason: "initial",
            action: Up,
            preserved: true,
            observation: Observable,
            ..Self::default()
        }
    }
    fn reject(self, reason: Text) -> Self {
        Self {
            phase: Rejected,
            reason,
            ..self
        }
    }
    fn json(self) -> Value {
        let s = self;
        json!({
        "phase":s.phase.text(),"durable_phase":s.durable.optional(),"revision":s.revision,"desired_value":s.desired.text(),"actual_value":s.actual.text(),"persisted_effect":s.persisted.text(),"applied_effect":s.applied.text(),"actual_effect":s.effect.text(),"operation_serial":s.serial,"operation_id":if s.op==0{String::new()}else{format!("op-{}",s.op)},"interface_id":"if-eth0","input_digest":s.input.text(),"result_saved":s.saved,"resume_phase":s.resume.optional(),"compensated":s.compensated,"reason":s.reason,"action":s.action.text(),"expected_revision":s.expected,"idempotency_key":s.key.optional(),"idempotency_plan":s.plan.text(),"lock_owner":s.owner.optional(),"actual_preserved":s.preserved,"irreversible":s.irreversible,"applied_value":s.value.optional(),"applied_visible":s.visible,"applied_addresses":addresses(s.explicit),"observed_addresses":addresses(s.observed),"reconcile_operations":s.record.into_iter().map(|(id,p)|(key(id),p.text())).collect::<Vec<_>>(),"observed_outcome":s.observation.text(),"plan_irreversible":s.planned,"executed_irreversible":s.executed
        })
    }
}
// Declarative transition relation used both to discover states and to predict each pair.
fn oracle(s: State, e: Event) -> State {
    let outcome = e.outcome;
    let success = |reason| State {
        phase: Applied,
        durable: Applying,
        actual: s.desired,
        owner: Empty,
        applied: Completed,
        effect: Completed,
        value: s.desired,
        explicit: match (s.action, s.desired) {
            (Add | Replace, Old) => 1,
            (Add | Replace, _) => 2,
            _ => 0,
        },
        reason,
        ..s
    };
    let recovery = |reason, actual| State {
        phase: Recovery,
        actual,
        applied: Failed,
        effect: Failed,
        owner: Empty,
        reason,
        ..s
    };
    let unknown = |reason, actual| State {
        phase: Unknown,
        actual,
        applied: Unknown,
        effect: Unknown,
        saved: false,
        reason,
        ..s
    };
    match (e.kind, s.phase) {
        (Lock, _) if s.owner == e.owner => s.reject("self-lock"),
        (Lock, _) if s.owner != Empty => s.reject("lock-busy"),
        (Lock, Idle | Planned) => State {
            owner: e.owner,
            reason: "lock-held",
            ..s
        },
        (Lock, _) => s.reject("invalid-lock-phase"),
        (Unlock, _) if s.owner != Empty => {
            if e.owner == s.owner {
                State {
                    owner: Empty,
                    reason: "lock-released",
                    ..s
                }
            } else {
                s.reject("lock-owner-mismatch")
            }
        }
        (Plan, Idle | Planned) => {
            let plan = Digest(e.action, e.rev);
            let irreversible = matches!(e.action, Down | Replace);
            if !ACTIONS.contains(&e.action) {
                s.reject("unsupported-action")
            } else if matches!(e.action, Add | Replace) && e.admin.is_some() {
                s.reject("invalid-request")
            } else if s.key == e.key && s.plan != plan {
                s.reject("idempotency-plan-conflict")
            } else if s.phase == Planned {
                s
            } else {
                State {
                    phase: Planned,
                    reason: "plan-only",
                    action: e.action,
                    expected: Some(e.rev),
                    key: e.key,
                    plan,
                    irreversible,
                    planned: irreversible,
                    ..s
                }
            }
        }
        (Submit, Planned) if !e.valid => s.reject("invalid-request"),
        (Submit, Planned) if e.action != s.action => s.reject("action-conflict"),
        (Submit, Planned) if s.owner != e.owner => s.reject(if s.owner == Empty {
            "lock-not-held"
        } else {
            "lock-busy"
        }),
        (Submit, Planned) if !e.cas || s.expected != Some(s.revision) => {
            s.reject("revision-conflict")
        }
        (Submit, Planned) if s.irreversible && !e.confirm => {
            s.reject("irreversible-confirmation-required")
        }
        (Submit, Planned) if s.observation == Unobservable => s.reject("observe-unknown"),
        (Submit, Planned) => State {
            phase: Accepted,
            durable: Empty,
            planned: s.irreversible,
            serial: s.serial + 1,
            op: s.serial + 1,
            input: s.plan,
            persisted: Running,
            reason: "accepted",
            ..s
        },
        (AcceptSave, Accepted) if outcome == OkSave => State {
            phase: Persisted,
            durable: Accepted,
            reason: "accepted-durable",
            ..s
        },
        (DesiredSave, Persisted) if s.persisted == Running && outcome == OkSave => State {
            revision: s.revision + 1,
            desired: New,
            persisted: Completed,
            owner: Empty,
            reason: "desired-durable",
            ..s
        },
        (AcceptSave, Accepted) | (DesiredSave, Persisted)
            if e.kind == AcceptSave || s.persisted == Running =>
        {
            State {
                phase: Unknown,
                actual: Old,
                saved: false,
                persisted: if outcome == Fail { Failed } else { Unknown },
                applied: NotStarted,
                effect: NotStarted,
                reason: match (e.kind, outcome) {
                    (AcceptSave, Fail) => "accept-save-fail",
                    (AcceptSave, _) => "accept-save-unknown",
                    (_, Fail) => "desired-save-fail",
                    _ => "desired-save-unknown",
                },
                ..s
            }
        }
        (Begin, Persisted) if s.persisted == Completed => State {
            phase: Applying,
            durable: Applying,
            applied: Running,
            reason: "applying",
            ..s
        },
        (Write, Applying) if e.action != s.action => s.reject("action-conflict"),
        (Write, Applying) => match outcome {
            OkSave => State {
                actual: New,
                reason: "write-ack",
                ..s
            },
            Fail => State {
                actual: Old,
                reason: "write-failed",
                ..s
            },
            Partial => State {
                actual: Partial,
                reason: "write-partial",
                ..s
            },
            _ => unknown("write-ack-unknown", Unknown),
        },
        (Readback, Applying) => match outcome {
            Consistent => success("readback-consistent"),
            Drift => recovery("readback-drift", Partial),
            _ => unknown("readback-unobservable", Unknown),
        },
        (Compensate, Applying) if matches!(s.reason, "write-failed" | "write-partial") => {
            match outcome {
                OkSave => State {
                    phase: Failed,
                    actual: Old,
                    compensated: true,
                    applied: Completed,
                    effect: Completed,
                    owner: Empty,
                    reason: "compensated",
                    ..s
                },
                Fail => recovery("compensation-fail", Partial),
                _ => State {
                    effect: Unknown,
                    ..recovery("compensation-unknown", Unknown)
                },
            }
        }
        (ResultSave, Applied | Failed | Recovery) if !s.saved => {
            if outcome == OkSave {
                State {
                    durable: s.phase,
                    saved: true,
                    reason: "terminal-durable",
                    ..s
                }
            } else {
                State {
                    phase: Unknown,
                    resume: s.phase,
                    reason: if outcome == Fail {
                        "result-save-fail"
                    } else {
                        "result-save-unknown"
                    },
                    ..s
                }
            }
        }
        (ResultSave, Unknown) if s.resume != Empty && outcome == OkSave => State {
            phase: s.resume,
            durable: s.resume,
            saved: true,
            resume: Empty,
            reason: "terminal-durable",
            ..s
        },
        (Replay, Idle | Planned) => s,
        (Replay, _) if !e.same || e.plan != s.plan => s.reject("idempotency-conflict"),
        (Observe, Unknown) if s.resume == Empty && s.durable == Applying => match outcome {
            Consistent => success("observed-after-lost-response"),
            Drift => recovery("observed-drift", Partial),
            _ => s,
        },
        (Rollback, Failed | Recovery | Unknown)
            if s.persisted == Completed && s.resume == Empty =>
        {
            if !e.cas {
                s.reject("rollback-revision-conflict")
            } else {
                State {
                    phase: Applying,
                    durable: Rollback,
                    revision: s.revision + 1,
                    desired: Old,
                    applied: Running,
                    effect: NotStarted,
                    serial: s.serial + 1,
                    op: s.serial + 1,
                    input: Digest(Rollback, 0),
                    saved: false,
                    compensated: false,
                    reason: "rollback-desired-durable",
                    ..s
                }
            }
        }
        (Reconcile, Persisted | Applying | Unknown)
            if s.persisted == Completed && s.resume == Empty =>
        {
            if e.op != s.op {
                return s.reject("reconcile-key-mismatch");
            }
            if s.record.is_some_and(|r| r.0 == e.op) {
                return s;
            }
            let refuse = |reason| State {
                phase: Failed,
                applied: NotStarted,
                effect: NotStarted,
                owner: Empty,
                reason,
                ..s
            };
            let next = match (e.interface, e.initial, e.write, e.last) {
                (Unobservable, _, _, _) if !e.confirm => {
                    refuse("reconcile-irreversible-unconfirmed")
                }
                (Unobservable, _, _, _) => refuse("reconcile-observe-unknown"),
                (Irreversible, _, _, _) if !e.confirm => {
                    refuse("reconcile-irreversible-unconfirmed")
                }
                (_, Unobservable, _, _) => unknown("reconcile-unobservable", s.actual),
                (_, Consistent, _, _) => success("reconcile-no-write-needed"),
                (_, _, Unknown | AckUnknown, _) => unknown("reconcile-write-ack-unknown", Unknown),
                (_, _, Fail, _) => recovery("reconcile-write-failed", s.actual),
                (_, _, Partial, _) => recovery("reconcile-partial", Partial),
                (_, _, _, Consistent) => success("reconcile-readback-consistent"),
                (_, _, _, Drift) => recovery("reconcile-drift", Partial),
                _ => unknown("reconcile-final-unobservable", s.actual),
            };
            State {
                record: Some((e.op, next.phase)),
                ..next
            }
        }
        (Fresh, Planned) if outcome == Unobservable => s.reject("observe-unknown"),
        (Fresh, Planned) => State {
            observation: Observable,
            irreversible: s.planned || e.irreversible,
            executed: e.irreversible,
            reason: "apply-time-observation",
            ..s
        },
        (Get, _) => {
            let actual = match outcome {
                Drift => Partial,
                Consistent if s.value != Empty => s.value,
                _ => s.actual,
            };
            State {
                actual,
                observed: if outcome == Unobservable {
                    0
                } else {
                    e.addresses
                },
                visible: outcome == Consistent
                    && s.value != Empty
                    && s.value == actual
                    && s.explicit & !e.addresses == 0,
                ..s
            }
        }
        _ => s,
    }
}
// Candidate implementation: mutate a private copy, independently of the oracle.
impl State {
    fn verified(&mut self, reason: Text) {
        self.phase = Applied;
        self.durable = Applying;
        self.actual = self.desired;
        self.owner = Empty;
        self.applied = Completed;
        self.effect = Completed;
        self.value = self.desired;
        self.explicit = if matches!(self.action, Add | Replace) {
            if self.desired == Old { 1 } else { 2 }
        } else {
            0
        };
        self.reason = reason;
    }
    fn uncertain(&mut self, reason: Text) {
        self.phase = Unknown;
        self.actual = Unknown;
        self.applied = Unknown;
        self.effect = Unknown;
        self.saved = false;
        self.reason = reason;
    }
    fn drift(&mut self, reason: Text) {
        self.phase = Recovery;
        self.actual = Partial;
        self.applied = Failed;
        self.effect = Failed;
        self.owner = Empty;
        self.reason = reason;
    }
    fn reconcile(&mut self, e: Event) {
        if self.op != e.op {
            *self = self.reject("reconcile-key-mismatch");
            return;
        }
        if self.record.is_some_and(|(op, _)| op == e.op) {
            return;
        }
        let actual = self.actual;
        if e.interface == Unobservable || (e.interface == Irreversible && !e.confirm) {
            self.phase = Failed;
            self.applied = NotStarted;
            self.effect = NotStarted;
            self.owner = Empty;
            self.reason = if e.interface == Unobservable && !e.confirm {
                "reconcile-irreversible-unconfirmed"
            } else if e.interface == Unobservable {
                "reconcile-observe-unknown"
            } else {
                "reconcile-irreversible-unconfirmed"
            };
        } else if e.initial == Unobservable {
            self.uncertain("reconcile-unobservable");
            self.actual = actual;
        } else if e.initial == Consistent {
            self.verified("reconcile-no-write-needed");
        } else if matches!(e.write, Unknown | AckUnknown) {
            self.uncertain("reconcile-write-ack-unknown");
        } else if e.write == Fail {
            self.drift("reconcile-write-failed");
            self.actual = actual;
        } else if e.write == Partial {
            self.drift("reconcile-partial");
        } else if e.last == Consistent {
            self.verified("reconcile-readback-consistent");
        } else if e.last == Drift {
            self.drift("reconcile-drift");
        } else {
            self.uncertain("reconcile-final-unobservable");
            self.actual = actual;
        }
        self.record = Some((e.op, self.phase));
    }
}
fn execute(mut s: State, e: Event) -> State {
    let o = e.outcome;
    match e.kind {
        Lock => {
            if s.owner == e.owner {
                return s.reject("self-lock");
            }
            if s.owner != Empty {
                return s.reject("lock-busy");
            }
            if !matches!(s.phase, Idle | Planned) {
                return s.reject("invalid-lock-phase");
            }
            s.owner = e.owner;
            s.reason = "lock-held";
        }
        Unlock if s.owner != Empty => {
            if s.owner != e.owner {
                return s.reject("lock-owner-mismatch");
            }
            s.owner = Empty;
            s.reason = "lock-released";
        }
        Fresh if s.phase == Planned => {
            if o == Unobservable {
                return s.reject("observe-unknown");
            }
            s.observation = Observable;
            s.executed = e.irreversible;
            s.irreversible = s.executed || s.planned;
            s.reason = "apply-time-observation";
        }
        Plan if matches!(s.phase, Idle | Planned) => {
            if !ACTIONS.contains(&e.action) {
                return s.reject("unsupported-action");
            }
            if (e.action == Add || e.action == Replace) && e.admin.is_some() {
                return s.reject("invalid-request");
            }
            let digest = Digest(e.action, e.rev);
            if s.key == e.key && s.plan != digest {
                return s.reject("idempotency-plan-conflict");
            }
            if s.phase == Planned {
                return s;
            }
            s.phase = Planned;
            s.action = e.action;
            s.expected = Some(e.rev);
            s.key = e.key;
            s.plan = digest;
            s.irreversible = e.action == Down || e.action == Replace;
            s.planned = s.irreversible;
            s.reason = "plan-only";
        }
        Submit if s.phase == Planned => {
            if !e.valid {
                return s.reject("invalid-request");
            }
            if e.action != s.action {
                return s.reject("action-conflict");
            }
            if s.owner == Empty {
                return s.reject("lock-not-held");
            }
            if s.owner != e.owner {
                return s.reject("lock-busy");
            }
            if !e.cas || Some(s.revision) != s.expected {
                return s.reject("revision-conflict");
            }
            if !e.confirm && s.irreversible {
                return s.reject("irreversible-confirmation-required");
            }
            if s.observation == Unobservable {
                return s.reject("observe-unknown");
            }
            s.phase = Accepted;
            s.planned = s.irreversible;
            s.serial += 1;
            s.op = s.serial;
            s.input = s.plan;
            s.persisted = Running;
            s.reason = "accepted";
        }
        AcceptSave if s.phase == Accepted => {
            if o == OkSave {
                s.phase = Persisted;
                s.durable = Accepted;
                s.reason = "accepted-durable";
            } else {
                s.uncertain(if o == Fail {
                    "accept-save-fail"
                } else {
                    "accept-save-unknown"
                });
                s.actual = Old;
                s.persisted = if o == Fail { Failed } else { Unknown };
                s.applied = NotStarted;
                s.effect = NotStarted;
            }
        }
        DesiredSave if s.phase == Persisted && s.persisted == Running => {
            if o == OkSave {
                s.revision += 1;
                s.desired = New;
                s.persisted = Completed;
                s.owner = Empty;
                s.reason = "desired-durable";
            } else {
                s.uncertain(if o == Fail {
                    "desired-save-fail"
                } else {
                    "desired-save-unknown"
                });
                s.actual = Old;
                s.persisted = if o == Fail { Failed } else { Unknown };
                s.applied = NotStarted;
                s.effect = NotStarted;
            }
        }
        Begin if s.phase == Persisted && s.persisted == Completed => {
            s.phase = Applying;
            s.durable = Applying;
            s.applied = Running;
            s.reason = "applying";
        }
        Write if s.phase == Applying => {
            if e.action != s.action {
                return s.reject("action-conflict");
            }
            if matches!(o, Unknown | AckUnknown) {
                s.uncertain("write-ack-unknown")
            } else {
                (s.actual, s.reason) = match o {
                    OkSave => (New, "write-ack"),
                    Fail => (Old, "write-failed"),
                    Partial => (Partial, "write-partial"),
                    _ => unreachable!(),
                }
            }
        }
        Readback if s.phase == Applying => {
            if o == Consistent {
                s.verified("readback-consistent")
            } else if o == Drift {
                s.drift("readback-drift")
            } else {
                s.uncertain("readback-unobservable")
            }
        }
        Compensate
            if s.phase == Applying && matches!(s.reason, "write-failed" | "write-partial") =>
        {
            if o == OkSave {
                s.phase = Failed;
                s.actual = Old;
                s.compensated = true;
                s.applied = Completed;
                s.effect = Completed;
                s.owner = Empty;
                s.reason = "compensated";
            } else {
                s.drift("compensation-fail");
                if o == Unknown {
                    s.actual = Unknown;
                    s.effect = Unknown;
                    s.reason = "compensation-unknown";
                }
            }
        }
        ResultSave => {
            if s.phase == Unknown && s.resume != Empty && o == OkSave {
                s.phase = s.resume;
                s.resume = Empty;
            } else if s.saved || !matches!(s.phase, Applied | Failed | Recovery) {
                return s;
            }
            if o == OkSave {
                s.durable = s.phase;
                s.saved = true;
                s.reason = "terminal-durable";
            } else {
                s.resume = s.phase;
                s.phase = Unknown;
                s.reason = if o == Fail {
                    "result-save-fail"
                } else {
                    "result-save-unknown"
                };
            }
        }
        Replay if !matches!(s.phase, Idle | Planned) => {
            if !(e.same && e.plan == s.plan) {
                return s.reject("idempotency-conflict");
            }
        }
        Observe if s.phase == Unknown && s.resume == Empty && s.durable == Applying => {
            if o == Consistent {
                s.verified("observed-after-lost-response")
            } else if o == Drift {
                s.drift("observed-drift")
            }
        }
        Rollback
            if s.persisted == Completed
                && s.resume == Empty
                && matches!(s.phase, Failed | Recovery | Unknown) =>
        {
            if !e.cas {
                return s.reject("rollback-revision-conflict");
            }
            s.phase = Applying;
            s.durable = Rollback;
            s.revision += 1;
            s.desired = Old;
            s.applied = Running;
            s.effect = NotStarted;
            s.serial += 1;
            s.op = s.serial;
            s.input = Digest(Rollback, 0);
            s.saved = false;
            s.compensated = false;
            s.reason = "rollback-desired-durable";
        }
        Reconcile
            if s.persisted == Completed
                && s.resume == Empty
                && matches!(s.phase, Persisted | Applying | Unknown) =>
        {
            s.reconcile(e)
        }
        Get => {
            s.observed = if o == Unobservable { 0 } else { e.addresses };
            if o == Drift {
                s.actual = Partial
            } else if o == Consistent && s.value != Empty {
                s.actual = s.value
            }
            s.visible = o == Consistent
                && s.value != Empty
                && s.value == s.actual
                && s.explicit & s.observed == s.explicit;
        }
        _ => {}
    }
    s
}
fn triggers(m: Text, e: Event) -> bool {
    match m {
        "ack-is-applied" => e.kind == Write && e.outcome == OkSave,
        "cas-after-write"
        | "skip-lock-check"
        | "lock-without-cas"
        | "confirm-irreversible-ignored" => e.kind == Submit && e.valid,
        "auto-rollback" => e.kind == Write && e.outcome == Fail,
        "lost-response-replay" => e.kind == Replay,
        "readback-failure-success" => e.kind == Readback && e.outcome == Unobservable,
        "persist-failure-success" => e.kind == DesiredSave && e.outcome != OkSave,
        "compensation-failure-success" => e.kind == Compensate && e.outcome != OkSave,
        "rollback-without-reconcile" => e.kind == Rollback && e.cas,
        "idempotency-plan-conflict-ignored" => e.kind == Plan,
        "reconcile-no-convergence" => {
            e.kind == Reconcile
                && e.initial != Unobservable
                && e.write == OkSave
                && e.last == Consistent
        }
        "self-lock-allowed" => e.kind == Lock,
        "action-mismatch-write" => e.kind == Write && e.outcome == OkSave && e.action != Empty,
        "ipv4-add-deletes" => e.kind == Write && e.outcome == OkSave && e.action == Add,
        "ack-unknown-as-success" => e.kind == Write && matches!(e.outcome, Unknown | AckUnknown),
        "reconcile-partial-not-returned" => {
            e.kind == Reconcile && e.initial == Drift && e.write == Partial
        }
        "reconcile-key-reused" => {
            e.kind == Reconcile && e.op == 0 && e.interface == Clear && e.confirm
        }
        "applied-without-observed-filter" => e.kind == Get,
        "ipv4-admin-up-allowed" => {
            e.kind == Plan && matches!(e.action, Add | Replace) && e.admin.is_some()
        }
        "reconcile-confirm-ignored" => {
            e.kind == Reconcile
                && !e.confirm
                && e.initial == Drift
                && e.write == OkSave
                && e.last == Consistent
                && matches!(e.op, 1 | 2)
        }
        "plan-irreversibility-stale" => {
            e.kind == Fresh && e.outcome == Observable && e.irreversible
        }
        "observe-failure-as-reversible" | "unknown-effect-left-running" => {
            e.kind == Fresh && e.outcome == Unobservable
        }
        "reconcile-prescan-vouches-for-peer" => {
            e.kind == Reconcile && e.interface == Irreversible && !e.confirm
        }
        _ => false,
    }
}
// Called only on trigger events; off-trigger lock-window events use the base executor.
fn mutated(s: State, e: Event, m: Text) -> State {
    let accept = |reason| State {
        phase: Accepted,
        serial: s.serial + 1,
        input: s.plan,
        persisted: Running,
        reason,
        ..s
    };
    let success = |reason| State {
        phase: Applied,
        applied: Completed,
        effect: Completed,
        reason,
        ..s
    };
    match m {
        "ack-is-applied" if s.phase == Applying => success(m),
        "cas-after-write" if s.phase == Planned => State {
            input: Digest(Intent, 0),
            ..accept("accepted")
        },
        "auto-rollback" if s.phase == Applying => State {
            phase: Failed,
            desired: Old,
            actual: Old,
            compensated: true,
            ..success(m)
        },
        "lost-response-replay" if s.phase == Unknown => State {
            phase: Applying,
            reason: "blind-replay",
            ..s
        },
        "readback-failure-success" => success("unobservable-as-success"),
        "persist-failure-success" => State {
            revision: s.revision + 1,
            desired: New,
            persisted: Completed,
            reason: "persist-failure-as-success",
            ..s
        },
        "compensation-failure-success" => State {
            phase: Failed,
            compensated: true,
            reason: "compensation-as-success",
            ..s
        },
        "rollback-without-reconcile" => State {
            revision: s.revision + 1,
            desired: Old,
            actual: Old,
            persisted: Completed,
            saved: true,
            durable: Applied,
            ..success("rollback-without-readback")
        },
        "skip-lock-check" if s.phase == Planned => State {
            owner: e.owner,
            ..accept("lock-check-skipped")
        },
        "lock-without-cas" if s.phase == Planned && s.owner == e.owner => {
            accept("stale-cas-accepted")
        }
        "ipv4-admin-up-allowed" if matches!(s.phase, Idle | Planned) => {
            execute(s, Event { admin: None, ..e })
        }
        "reconcile-confirm-ignored" => execute(s, Event { confirm: true, ..e }),
        "idempotency-plan-conflict-ignored" if matches!(s.phase, Idle | Planned) => State {
            phase: Planned,
            action: e.action,
            expected: Some(e.rev),
            key: e.key,
            plan: Digest(e.action, e.rev),
            irreversible: matches!(e.action, Down | Replace),
            reason: "plan-replaced",
            ..s
        },
        "confirm-irreversible-ignored" if s.phase == Planned && s.irreversible && !e.confirm => {
            accept("confirmation-ignored")
        }
        "ack-unknown-as-success" if s.phase == Applying => success("unknown-ack-as-success"),
        "reconcile-partial-not-returned"
            if s.persisted == Completed && matches!(s.phase, Persisted | Applying | Unknown) =>
        {
            State {
                record: s.record,
                ..execute(s, e)
            }
        }
        "reconcile-key-reused" if s.persisted == Completed && e.op != s.op => {
            execute(State { record: None, ..s }, Event { op: s.op, ..e })
        }
        "applied-without-observed-filter" if s.value != Empty => State { visible: true, ..s },
        "reconcile-no-convergence" => State {
            phase: Recovery,
            applied: Failed,
            effect: Failed,
            owner: Empty,
            reason: "reconcile-never-converges",
            ..s
        },
        "plan-irreversibility-stale" if s.phase == Planned => State {
            observation: Observable,
            irreversible: s.planned,
            reason: m,
            ..s
        },
        "observe-failure-as-reversible" if s.phase == Planned => State {
            observation: Observable,
            irreversible: false,
            reason: m,
            ..s
        },
        "reconcile-prescan-vouches-for-peer" => execute(
            s,
            Event {
                interface: Clear,
                ..e
            },
        ),
        "unknown-effect-left-running" if s.phase == Planned => State {
            phase: Unknown,
            applied: Running,
            reason: m,
            ..execute(s, e)
        },
        "self-lock-allowed" if s.owner == e.owner => State {
            reason: "self-lock-accepted",
            ..s
        },
        "action-mismatch-write" if s.phase == Applying && e.action != s.action => State {
            actual: New,
            reason: "wrong-action-write",
            ..s
        },
        "ipv4-add-deletes" if s.phase == Applying && s.action == Add => State {
            actual: New,
            preserved: false,
            reason: "existing-address-deleted",
            ..s
        },
        _ => execute(s, e),
    }
}
fn business_changed(b: State, a: State) -> bool {
    b.revision != a.revision
        || b.desired != a.desired
        || b.actual != a.actual
        || b.persisted != a.persisted
        || b.applied != a.applied
        || b.effect != a.effect
        || b.durable != a.durable
        || b.serial != a.serial
        || b.input != a.input
        || b.saved != a.saved
        || b.compensated != a.compensated
        || b.owner != a.owner
        || b.preserved != a.preserved
}
fn invariants(b: State, e: Event, a: State, mut fail: impl FnMut(Text)) {
    let k = e.kind;
    let o = e.outcome;
    let terminal = matches!(b.phase, Applied | Failed | Recovery);
    let confirmed = a.actual == a.desired && a.applied == Completed && a.effect == Completed;
    if matches!(k, Submit | Rollback | Reconcile)
        && ((k == Submit && !e.valid)
            || (matches!(k, Submit | Rollback) && !e.cas)
            || a.phase == Rejected)
        && business_changed(b, a)
    {
        fail("rejected_or_plan_has_no_business_effects")
    }
    if k == Lock && b.owner != Empty && business_changed(b, a) {
        fail("contended_lock_has_no_business_effects")
    }
    if k == DesiredSave && b.phase == Persisted && o == OkSave && a.owner != Empty {
        fail("durable_commit_releases_lock")
    }
    if k == Submit && b.phase == Planned {
        if a.phase == Accepted {
            if a.owner != e.owner {
                fail("submit_requires_owned_lock")
            }
            if a.expected != Some(b.revision) {
                fail("cas_read_check_write_window_uses_current_revision")
            }
        }
        if b.irreversible && a.phase != Rejected && !e.confirm {
            fail("irreversible_apply_requires_confirmation")
        }
    }
    if !ACTIONS.contains(&b.action) || !ACTIONS.contains(&a.action) {
        fail("action_is_declared_and_consistent")
    }
    if k == Write && b.phase == Applying && a.phase != Rejected && e.action != b.action {
        fail("write_action_matches_plan")
    }
    if a.action == Add && !a.preserved {
        fail("ipv4_add_preserves_existing_addresses")
    }
    if k == Write
        && b.phase == Applying
        && matches!(o, Unknown | AckUnknown)
        && a.phase != Rejected
        && !(a.phase == Unknown && a.applied == Unknown && a.effect == Unknown && !a.compensated)
    {
        fail("unknown_ack_is_not_success_or_compensation")
    }
    if k == Reconcile
        && b.persisted == Completed
        && b.resume == Empty
        && matches!(b.phase, Persisted | Applying | Unknown)
        && b.record.is_none()
        && let Some((key, phase)) = a.record
    {
        if a.phase != Rejected {
            if key != b.op {
                fail("reconcile_key_is_stable_and_unique_per_operation")
            }
            if e.initial == Drift && e.write == Partial && e.interface == Clear && phase != Recovery
            {
                fail("partial_reconcile_remains_in_returned_operations")
            }
        }
        if e.op == b.op
            && e.initial != Unobservable
            && e.write == OkSave
            && e.last == Consistent
            && e.interface == Clear
            && !(a.phase == Applied && confirmed)
        {
            fail("reconcile_converges_after_confirmed_readback")
        }
    }
    if k == Replay && e.same && e.plan == b.plan && b != a {
        fail("idempotent_replay_changes_record")
    }
    if a.phase == Applied
        && !matches!(b.phase, Applied | Unknown)
        && !(matches!(a.durable, Applying | Applied)
            && a.persisted == Completed
            && confirmed
            && (!a.saved || a.durable == Applied))
    {
        fail("applied_requires_durable_persistence_and_readback")
    }
    if b.phase == Applying
        && b.durable != Rollback
        && matches!(a.phase, Failed | Recovery)
        && (a.desired != New || a.persisted != Completed)
    {
        fail("apply_failure_does_not_revert_persisted_desired")
    }
    if !matches!(b.phase, Failed | Unknown)
        && a.phase == Failed
        && a.durable == Failed
        && !(a.saved && a.compensated && a.actual == Old)
    {
        fail("failed_requires_confirmed_compensation")
    }
    if a.phase == Recovery && a.saved && a.durable != Recovery {
        fail("recovery_terminal_must_be_durable")
    }
    if b.phase != Unknown
        && a.phase == Unknown
        && a.applied == Completed
        && a.effect == Completed
        && !matches!(a.resume, Applied | Failed | Recovery)
    {
        fail("unknown_must_not_claim_new_success")
    }
    if k == ResultSave && terminal && !b.saved && o != OkSave && a.saved {
        fail("failed_result_persistence_claims_durable_success")
    }
    if k == AcceptSave
        && b.phase == Accepted
        && o != OkSave
        && !matches!(a.phase, Unknown | Rejected)
    {
        fail("failed_accept_persistence_must_stop_before_apply")
    }
    if k == DesiredSave
        && b.phase == Persisted
        && b.persisted == Running
        && o != OkSave
        && !matches!(a.phase, Unknown | Rejected)
    {
        fail("failed_desired_persistence_must_stop_before_apply")
    }
    if k == Rollback
        && e.cas
        && matches!(b.phase, Failed | Recovery | Unknown)
        && a.phase == Applying
    {
        if a.revision != b.revision + 1 || a.desired != Old {
            fail("rollback_is_new_durable_desired_revision")
        }
        if a.actual != b.actual {
            fail("rollback_must_not_claim_effects_before_reconcile")
        }
    }
    if k == Get {
        if a.visible
            != (o == Consistent
                && b.value != Empty
                && b.value == a.actual
                && b.explicit & !e.addresses == 0)
        {
            fail("applied_is_filtered_by_later_observation")
        }
        if a.explicit & !e.addresses != 0 && a.visible {
            fail("applied_contains_only_confirmed_explicit_addresses")
        }
        if o != Unobservable && a.observed != e.addresses {
            fail("observed_contains_full_effective_address_set")
        }
    }
    if k == Fresh && b.phase == Planned {
        if o == Unobservable && (a.phase != Rejected || business_changed(b, a)) {
            fail("unobservable_apply_is_refused_before_any_effect")
        }
        if o == Observable {
            if e.irreversible && !b.irreversible && !a.irreversible {
                fail("apply_time_observation_adds_irreversibility")
            }
            if b.planned && !a.irreversible {
                fail("apply_time_observation_never_relaxes_plan_irreversibility")
            }
            if a.executed != e.irreversible {
                fail("executed_irreversible_points_come_from_the_fresh_plan")
            }
        }
    }
    if k == Submit
        && b.phase == Planned
        && b.observation == Observable
        && b.irreversible
        && !e.confirm
        && a.phase != Rejected
    {
        fail("apply_time_irreversibility_requires_confirmation")
    }
    if k == Reconcile
        && b.persisted == Completed
        && b.resume == Empty
        && e.interface == Unobservable
        && a.phase != Rejected
        && b.record.is_none()
        && let Some((_, phase)) = a.record
        && (phase != Failed || a.applied != NotStarted || a.effect != NotStarted)
    {
        fail("unobservable_per_interface_write_is_a_named_failure")
    }
    if !matches!(a.phase, Idle | Planned | Rejected) && a.serial == 0 {
        fail("operation_ledger_precedes_side_effects")
    }
}
struct Node {
    state: State,
    parent: Option<(usize, Event)>,
}
fn reachable(events: &[Event]) -> Vec<Node> {
    let initial = State::initial();
    let mut seen = HashSet::from([initial]);
    let mut nodes = vec![Node {
        state: initial,
        parent: None,
    }];
    let mut start = 0;
    for _ in 0..DEPTH {
        let end = nodes.len();
        for index in start..end {
            let s = nodes[index].state;
            for &e in events {
                let mut next = oracle(s, e);
                if next.revision > 2 || next.serial > 2 {
                    continue;
                }
                if next.phase != Applying {
                    next.reason = ""
                }
                if next != s && seen.insert(next) {
                    nodes.push(Node {
                        state: next,
                        parent: Some((index, e)),
                    })
                }
            }
        }
        if end == nodes.len() {
            break;
        }
        start = end;
    }
    nodes
}
fn trace(nodes: &[Node], mut i: usize) -> Vec<Value> {
    let mut path = Vec::new();
    while let Some((parent, event)) = nodes[i].parent {
        path.push(event.json());
        i = parent;
    }
    path.reverse();
    path
}
#[derive(Default)]
struct Checks {
    violated: BTreeSet<Text>,
    examples: Vec<Value>,
    schedules: usize,
    max_accepted: usize,
    mismatches: u64,
    pairs: u64,
}
fn locks(m: Text) -> Checks {
    let mut result = Checks::default();
    let step = |s, e| {
        if triggers(m, e) {
            mutated(s, e, m)
        } else {
            execute(s, e)
        }
    };
    let planned = step(
        State::initial(),
        Event {
            action: Up,
            key: Key1,
            ..Event::new(Plan)
        },
    );
    let lock = |owner| Event {
        owner,
        ..Event::new(Lock)
    };
    let submit = |owner| Event {
        owner,
        valid: true,
        cas: true,
        action: Up,
        ..Event::new(Submit)
    };
    let req = [lock(A), submit(A), lock(B), submit(B)];
    let commit = |s| {
        step(
            step(
                s,
                Event {
                    outcome: OkSave,
                    ..Event::new(AcceptSave)
                },
            ),
            Event {
                outcome: OkSave,
                ..Event::new(DesiredSave)
            },
        )
    };
    for i in 0..4 {
        for j in 0..4 {
            if j == i {
                continue;
            }
            for k in 0..4 {
                if k == i || k == j {
                    continue;
                }
                let order = [req[i], req[j], req[k], req[6 - i - j - k]];
                let mut s = planned;
                let mut accepted = Vec::new();
                for e in order {
                    let before = s;
                    s = step(s, e);
                    if e.kind == Submit && before.phase == Planned && s.phase == Accepted {
                        accepted.push(e.owner.text())
                    }
                }
                let mut commits = 0usize;
                if s.phase == Accepted {
                    s = commit(s);
                    commits = usize::from(s.revision == 1 && s.persisted == Completed)
                }
                result.schedules += 1;
                result.max_accepted = result.max_accepted.max(accepted.len());
                if accepted.windows(2).any(|pair| pair[0] != pair[1]) || commits > 1 {
                    let name = "same_revision_operators_cannot_both_commit";
                    result.violated.insert(name);
                    result.examples.push(json!({"invariant":name,"trace":order.map(|e|{let mut item=e.json();item.as_object_mut().unwrap().remove("confirm_irreversible");item}),"accepted":accepted,"commits":commits}));
                }
            }
        }
    }
    let committed = commit(step(step(planned, lock(A)), submit(A)));
    let snapshot = State {
        phase: Planned,
        owner: Empty,
        reason: "",
        ..committed
    };
    let stale = step(step(snapshot, lock(B)), submit(B));
    if stale.phase != Rejected || stale.reason != "revision-conflict" {
        let name = "stale_revision_cannot_commit_after_lock_release";
        result.violated.insert(name);
        result
            .examples
            .push(json!({"invariant":name,"trace":[],"commits":0,"actual":stale.json()}));
    }
    result
}
fn matrix(nodes: &[Node], events: &[Event], m: Text) -> Checks {
    let mut checks = locks(m);
    let limit = if m.is_empty() { 200 } else { 1 };
    for (i, node) in nodes.iter().enumerate() {
        let s = node.state;
        for &e in events {
            checks.pairs += 1;
            let expected = oracle(s, e);
            let actual = if m.is_empty() {
                execute(s, e)
            } else {
                mutated(s, e, m)
            };
            let mut fail = |name: Text| {
                checks.violated.insert(name);
                if checks.examples.len() < limit {
                    checks.examples.push(json!({"invariant":name,"trace":trace(nodes,i),"event":e.json(),"expected":expected.json(),"actual":actual.json()}));
                }
            };
            if expected != actual {
                checks.mismatches += 1;
                fail("model_matches_independent_oracle")
            }
            invariants(s, e, actual, fail);
        }
    }
    checks
}
pub fn check() -> Result<Value, String> {
    let events = events();
    let nodes = reachable(&events);
    let base = matrix(&nodes, &events, "");
    let mut audit = Vec::new();
    let mut passed = base.violated.is_empty();
    for &m in MUTANTS {
        let subset = events
            .iter()
            .copied()
            .filter(|&e| triggers(m, e))
            .collect::<Vec<_>>();
        let run = matrix(&nodes, &subset, m);
        let killed = !run.violated.is_empty() && run.mismatches != 0;
        passed &= killed;
        audit.push(json!({"mutant":m,"status":if run.violated.is_empty(){"passed"}else{"failed"},"pairs":run.pairs,"mismatches":run.mismatches,"first_counterexample":run.examples.first()}));
    }
    let mut counts = BTreeMap::new();
    for phase in PHASES {
        counts.insert(phase.text(), 0usize);
    }
    for node in &nodes {
        *counts
            .get_mut(node.state.phase.text())
            .ok_or_else(|| "undeclared network phase".to_owned())? += 1;
    }
    let mut event_checks = BTreeMap::new();
    for event in &events {
        *event_checks.entry(event.kind.text()).or_insert(0usize) += nodes.len();
    }
    let reached = PHASES
        .into_iter()
        .map(Symbol::text)
        .filter(|p| counts[p] > 0)
        .collect::<Vec<_>>();
    let verdicts = INVARIANTS
        .iter()
        .map(|&name| (name, !base.violated.contains(name)))
        .collect::<BTreeMap<_, _>>();
    Ok(
        json!({"schema_version":1,"status":if passed{"passed"}else{"failed"},
"method":"bounded reachability plus exhaustive reachable-state/event differential matrix",
"scope":"network operation contract; not a Rust, kernel, crash-consistency or fsync proof",
"coverage":{"phases":PHASES.map(Symbol::text),"actions":ACTIONS.map(Symbol::text),"event_kinds":event_checks.keys().collect::<Vec<_>>(),
"event_payloads":events.len(),"reachable_states":nodes.len(),"reachable_phases":reached,"state_counts":counts,"max_depth":DEPTH,
"state_event_pairs":base.pairs,"event_checks":event_checks,"declared_state_event_pairs":nodes.len()*events.len(),"counterexamples_retained":base.examples.len(),
"matrix":{"walked":true,"reason":"every reachable pair visited"},
"lock_windows":{"schedules":base.schedules,"max_accepted_operators":base.max_accepted},
"differential":{"enabled":true,"pairs":base.pairs,"mismatches":base.mismatches,"mutants":[]}},
"invariants":verdicts,"counterexamples":base.examples,"mutants":audit}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exhaustive_matrix_and_mutants() {
        let report = check().unwrap();
        let coverage = &report["coverage"];
        assert_eq!(coverage["max_depth"], 10);
        assert_eq!(coverage["event_payloads"], 788);
        assert_eq!(coverage["reachable_states"], 27225);
        assert_eq!(coverage["state_event_pairs"], 21453300);
        assert_eq!(coverage["declared_state_event_pairs"], 21453300);
        assert_eq!(coverage["reachable_phases"], coverage["phases"]);
        assert_eq!(coverage["matrix"]["walked"], true);
        assert_eq!(coverage["differential"]["enabled"], true);
        assert_eq!(coverage["differential"]["mismatches"], 0);
        assert_eq!(coverage["lock_windows"]["schedules"], 24);
        assert_eq!(coverage["lock_windows"]["max_accepted_operators"], 1);
        assert_eq!(report["counterexamples"], json!([]));
        assert_eq!(report["status"], "passed");
        let invariants = report["invariants"].as_object().unwrap();
        assert_eq!(invariants.len(), 38);
        assert!(invariants.values().all(|result| result == true));

        // Frozen audit rebaselined after P1-8(d); the original dec2b8f snapshot
        // is retained under `previous_dec2b8f_audit` and `rebaseline` records
        // the three entries whose counts changed. The other 23 stay identical.
        let expected: Value =
            serde_json::from_str(include_str!("../fixtures/network-audit-dec2b8f.json")).unwrap();
        let audit = report["mutants"].as_array().unwrap();
        let reference = expected["audit"].as_array().unwrap();
        assert_eq!(reference.len(), 26);
        assert_eq!(audit.len(), reference.len());
        for (actual, baseline) in audit.iter().zip(reference) {
            assert_eq!(actual, baseline, "{}", baseline["mutant"]);
        }
        // The rebaseline is limited to three mutants; every other entry and
        // every pair count must match the historical dec2b8f snapshot exactly.
        let previous = expected["previous_dec2b8f_audit"].as_array().unwrap();
        assert_eq!(previous.len(), 26);
        let changed = expected["rebaseline"]["changed_mutants"]
            .as_object()
            .unwrap();
        assert_eq!(changed.len(), 3);
        for (name, entry) in changed {
            assert_eq!(entry["status_before"], "failed", "{name}");
            assert_eq!(entry["status_after"], "failed", "{name}");
            assert_eq!(entry["pairs_before"], entry["pairs_after"], "{name}");
            assert!(entry["mismatches_before"].as_u64().unwrap() > 0, "{name}");
            assert!(entry["mismatches_after"].as_u64().unwrap() > 0, "{name}");
            assert_ne!(
                entry["mismatches_before"], entry["mismatches_after"],
                "{name}"
            );
        }
        for (actual, historical) in audit.iter().zip(previous) {
            let name = actual["mutant"].as_str().unwrap();
            assert_eq!(actual["pairs"], historical["pairs"], "{name}");
            assert_eq!(actual["status"], historical["status"], "{name}");
            if !changed.contains_key(name) {
                assert_eq!(actual, historical, "{name}");
            }
        }
        if let Ok(path) = std::env::var("NET_FORMAL_BASELINE") {
            let expected: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            for field in ["coverage", "invariants", "counterexamples"] {
                assert_eq!(report[field], expected[field], "{field}")
            }
        }
        if let Ok(path) = std::env::var("NET_FORMAL_AUDIT") {
            let expected: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let reference = expected["audit"].as_array().unwrap();
            assert_eq!(reference.len(), audit.len());
            for (a, b) in audit.iter().zip(reference) {
                assert_eq!(a, b, "{}", a["mutant"])
            }
        }
    }
    #[test]
    fn fresh_observation_cannot_revoke_consent() {
        let plan = Event {
            action: Down,
            key: Key1,
            ..Event::new(Plan)
        };
        let state = execute(State::initial(), plan);
        let fresh = Event {
            outcome: Observable,
            ..Event::new(Fresh)
        };
        let observed = execute(state, fresh);
        assert!(observed.irreversible);
        assert!(!observed.executed);
        assert_eq!(observed, oracle(state, fresh));
    }
    #[test]
    fn partial_reconcile_is_recorded_once() {
        let s = State {
            phase: Persisted,
            persisted: Completed,
            op: 1,
            serial: 1,
            ..State::initial()
        };
        let e = Event {
            op: 1,
            interface: Clear,
            initial: Drift,
            write: Partial,
            last: Consistent,
            ..Event::new(Reconcile)
        };
        let a = execute(s, e);
        assert_eq!(a.record, Some((1, Recovery)));
        assert_eq!(a, oracle(s, e));
        let retry = State {
            phase: Unknown,
            ..a
        };
        assert_eq!(execute(retry, e), retry);
    }
    #[test]
    fn unconfirmed_irreversible_and_unobservable_reconcile_are_named_failures() {
        // P1-8(d): there is no whole-batch rejection. An interface that is
        // irreversible or unobservable (and therefore of unknown
        // irreversibility) without its own confirmation is a named `failed`
        // operation with no write; it is never silently treated as reversible.
        for interface in [Irreversible, Unobservable] {
            for confirm in [false, true] {
                let s = State {
                    phase: Persisted,
                    persisted: Completed,
                    op: 1,
                    serial: 1,
                    irreversible: true,
                    ..State::initial()
                };
                let e = Event {
                    op: 1,
                    interface,
                    initial: Drift,
                    write: OkSave,
                    last: Consistent,
                    confirm,
                    ..Event::new(Reconcile)
                };
                let a = execute(s, e);
                assert_eq!(a, oracle(s, e));
                if !confirm {
                    assert_eq!(a.phase, Failed, "{interface:?} unconfirmed");
                    assert_eq!(a.reason, "reconcile-irreversible-unconfirmed");
                    assert_eq!((a.applied, a.effect), (NotStarted, NotStarted));
                    assert_eq!(a.record, Some((1, Failed)));
                }
            }
        }
        // Confirming the whole batch (`confirm_irreversible=true`) still
        // reconciles an unobservable interface as an observe failure, not an
        // unconfirmed refusal. The named failure remains, with no write.
        let s = State {
            phase: Persisted,
            persisted: Completed,
            op: 1,
            serial: 1,
            ..State::initial()
        };
        let e = Event {
            op: 1,
            interface: Unobservable,
            confirm: true,
            ..Event::new(Reconcile)
        };
        assert_eq!(execute(s, e), oracle(s, e));
        assert_eq!(execute(s, e).reason, "reconcile-observe-unknown");
    }
}
