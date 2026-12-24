//! Bounded model of the durable, namespace-scoped forwarding record.
//!
//! The record answers one question: who owns `net.ipv4.ip_forward` in this
//! namespace, and what value must it be restored to. Its identity is the network
//! namespace incarnation, not a path, and the namespace is compared before the
//! record's form or owner.
//!
//! A record this build cannot prove it may act on -- another namespace
//! incarnation, an earlier build's default name, the pre-global file, or one
//! that cannot be read -- is evidence, not ownership. It is never adopted,
//! restored, rewritten or deleted; it is reported as `restore_pending` with its
//! path and kind word, and a start proceeds without owning anything. Only a
//! live foreign owner refuses, and only the mutations refuse: a read reports
//! what it found instead of failing the caller.
//!
//! The oracle is declarative; the executor adds the defects the mutants inject.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Word = &'static str;
const DEPTH: usize = 3;
const NS: Word = "forwarding_foreign_namespace";
const UNREADABLE: Word = "forwarding_state_unreadable";
const SUPERSEDED: Word = "forwarding_state_no_namespace";
const LEGACY: Word = "forwarding_legacy_baseline";
const FOREIGN: Word = "forwarding_foreign";
const NO_BASELINE: Word = "forwarding_state";
const UNPROVABLE: [Word; 4] = ["foreign_namespace", "superseded", "legacy", "unreadable"];
const INVARIANTS: [Word; 19] = [
    "a_non_owner_never_mutates_the_record",
    "a_refusal_names_which_form_it_found",
    // B7: the record's identity is a network namespace, not a path.
    "a_cross_namespace_record_is_never_mutated",
    "the_namespace_is_checked_before_the_owner",
    // B8: an incarnation form is a cross-namespace record too. It is the one form
    // whose inode and boot *match* this namespace's, so a build that compares only
    // those two reports it as its own.
    "a_reused_inode_is_not_this_namespace",
    // B9 (M-b): an earlier build's default record is not adopted, and it is a debt
    // rather than an absence -- the two halves of "silently ignored" being a defect.
    "a_superseded_record_is_never_adopted",
    "a_superseded_record_is_a_debt_not_an_absence",
    "the_record_is_reserved_before_it_is_written",
    "the_first_observation_wins",
    "release_restores_the_recorded_value",
    "release_ends_the_record",
    "the_record_survives_a_crash",
    "status_never_mutates",
    // P0-5: the four unprovable forms are evidence, not ownership.
    "an_unprovable_record_is_never_adopted_restored_or_written",
    "an_unprovable_record_is_reported_pending_not_refused",
    "an_unprovable_record_does_not_block_a_start",
    "release_leaves_an_unprovable_record_as_found",
    // A live foreign owner refuses before any write, and a release or read leaves
    // it as found rather than claiming the namespace.
    "a_live_foreign_owner_refuses_before_any_write",
    "a_foreign_record_is_never_deleted_or_adopted",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    record: Word,
    netns: Word,
    baseline: Option<Word>,
    applied: bool,
    forwarding: Word,
    verdict: Word,
    mutation: Word,
    reason: Word,
    reserves: u8,
    writes: u8,
    releases: u8,
    refusals: u8,
}
const INITIAL: State = State {
    record: "ours",
    netns: "ours",
    baseline: Some("0"),
    applied: true,
    forwarding: "1",
    verdict: "none",
    mutation: "none",
    reason: "none",
    reserves: 0,
    writes: 0,
    releases: 0,
    refusals: 0,
};
impl State {
    fn json(self) -> Value {
        json!({"record":self.record,"netns":self.netns,"baseline":self.baseline,"applied":self.applied,"forwarding":self.forwarding,"verdict":self.verdict,"mutation":self.mutation,"reason":self.reason,"reserves":self.reserves,"writes":self.writes,"releases":self.releases,"refusals":self.refusals})
    }
}
fn is_unprovable(form: Word) -> bool {
    UNPROVABLE.contains(&form)
}
fn kind_of(form: Word) -> Word {
    match form {
        "foreign_namespace" => NS,
        "superseded" => SUPERSEDED,
        "legacy" => LEGACY,
        "unreadable" => UNREADABLE,
        "foreign" => FOREIGN,
        _ => "none",
    }
}
// What `Forwarding::observe` reports: the namespace is compared first, so a
// record written in another incarnation is never read as this namespace's.
fn observe(s: State) -> Word {
    match s.record {
        "absent" => return "absent",
        "legacy" => return "legacy",
        "unreadable" => return "unreadable",
        // The earlier build's record is found by path before the store loads, so
        // it belongs to the incarnation that derived that path; in another
        // incarnation the path is different and the namespace is what is left.
        "superseded" if s.netns == "ours" => return "superseded",
        _ => {}
    }
    if s.netns != "ours" {
        return "foreign_namespace";
    }
    s.record
}
// A fresh process observing the durable record: the record and the kernel value
// survive; process state and counters do not.
fn fresh(record: Word, netns: Word) -> State {
    // With no record there is no namespace to compare; a record this build
    // writes always belongs to the namespace it is written from.
    let netns = if record == "absent" { "ours" } else { netns };
    let (baseline, applied) = match record {
        "absent" | "unreadable" => (None, false),
        "legacy" | "superseded" => (Some("0"), false),
        _ => (Some("0"), true),
    };
    State {
        record,
        netns,
        baseline,
        applied,
        forwarding: if applied { "1" } else { "0" },
        ..INITIAL
    }
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Reserve(Word),
    Write(Word),
    Release(Word),
    Status(Word),
    Crash,
    Reopen(Word, Word),
}
use Event::*;
impl Event {
    fn kind(self) -> Word {
        match self {
            Reserve(_) => "reserve",
            Write(_) => "write",
            Release(_) => "release",
            Status(_) => "status",
            Crash => "crash",
            Reopen(..) => "reopen",
        }
    }
    fn json(self) -> Value {
        match self {
            Crash => json!({"kind":"crash"}),
            Reopen(record, netns) => json!({"kind":"reopen","record":record,"netns":netns}),
            Reserve(v) | Write(v) | Release(v) | Status(v) => {
                json!({"kind":self.kind(),"observe":v})
            }
        }
    }
}
fn events() -> Vec<Event> {
    let mut events = vec![
        Reserve("0"),
        Reserve("1"),
        Write("0"),
        Write("1"),
        Release("0"),
        Release("1"),
        Status("0"),
        Status("1"),
        Crash,
    ];
    for record in ["absent", "ours", "foreign", "legacy", "superseded", "unreadable"] {
        for netns in ["ours", "incarnation", "other", "boot"] {
            events.push(Reopen(record, netns));
        }
    }
    events
}

// Declarative relation. Only this unmutated side generates the reachable states.
fn oracle(s: State, e: Event) -> State {
    let clean = State {
        verdict: "none",
        mutation: "none",
        reason: "none",
        ..s
    };
    let refused = |reason: Word| State {
        verdict: "refused",
        reason,
        refusals: s.refusals + 1,
        ..clean
    };
    let pending = |form: Word| State {
        verdict: "pending",
        reason: kind_of(form),
        ..clean
    };
    match e {
        Crash => State {
            record: s.record,
            netns: s.netns,
            baseline: s.baseline,
            applied: s.applied,
            forwarding: s.forwarding,
            ..INITIAL
        },
        Reopen(record, netns) => fresh(record, netns),
        Status(_) => match observe(s) {
            "ours" => State {
                verdict: if s.baseline.is_some() { "debt" } else { "absent" },
                ..clean
            },
            "absent" => State {
                verdict: "absent",
                ..clean
            },
            "foreign" => State {
                verdict: "foreign",
                reason: FOREIGN,
                ..clean
            },
            "superseded" => State {
                verdict: "debt",
                reason: SUPERSEDED,
                ..clean
            },
            form => pending(form),
        },
        Reserve(v) => match observe(s) {
            "ours" => State {
                verdict: "proceed",
                reserves: s.reserves + 1,
                ..clean
            },
            "absent" => State {
                record: "ours",
                baseline: Some(v),
                applied: false,
                forwarding: v,
                verdict: "proceed",
                mutation: "reserved",
                reserves: s.reserves + 1,
                ..clean
            },
            "foreign" => refused(FOREIGN),
            form => pending(form),
        },
        Write(_) => match observe(s) {
            "ours" => State {
                applied: true,
                forwarding: "1",
                verdict: "proceed",
                mutation: "written",
                writes: s.writes + 1,
                ..clean
            },
            "foreign" => refused(FOREIGN),
            "absent" => refused(NO_BASELINE),
            form => pending(form),
        },
        Release(_) => match observe(s) {
            "ours" => State {
                record: "absent",
                baseline: None,
                applied: false,
                forwarding: if s.applied {
                    s.baseline.unwrap_or(s.forwarding)
                } else {
                    s.forwarding
                },
                verdict: "absent",
                mutation: if s.applied { "restored" } else { "cleared" },
                releases: s.releases + 1,
                ..clean
            },
            "foreign" => State {
                verdict: "left",
                reason: FOREIGN,
                releases: s.releases + 1,
                ..clean
            },
            "absent" => State {
                verdict: "absent",
                releases: s.releases + 1,
                ..clean
            },
            form => State {
                verdict: "left",
                reason: kind_of(form),
                releases: s.releases + 1,
                ..clean
            },
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Normal,
    IgnoreOwner,
    AdoptRecord,
    Overwrite,
    KeepRecord,
    AdoptNamespace,
    ReuseInode,
    IgnoreSuperseded,
    AdoptUnprovable,
    DeleteUnprovable,
    RefuseStatus,
}
use Fault::*;
const MUTANTS: [(Fault, Word); 10] = [
    (AdoptUnprovable, "unprovable-record-adopted"),
    (DeleteUnprovable, "unprovable-record-deleted"),
    (RefuseStatus, "unprovable-record-refused-by-status"),
    (IgnoreOwner, "owner-identity-ignored"),
    (AdoptRecord, "foreign-record-adopted"),
    (Overwrite, "baseline-overwritten-by-retry"),
    (KeepRecord, "release-keeps-record"),
    (AdoptNamespace, "foreign-namespace-adopted"),
    (ReuseInode, "reused-inode-adopted"),
    (IgnoreSuperseded, "superseded-record-treated-as-absent"),
];
fn exercises(f: Fault, e: Event) -> bool {
    match f {
        Normal | IgnoreOwner => true,
        AdoptRecord => matches!(e, Reserve(_) | Write(_)),
        Overwrite => matches!(e, Reserve(_)),
        KeepRecord => matches!(e, Release(_)),
        AdoptUnprovable => matches!(e, Reserve(_) | Write(_)),
        DeleteUnprovable => matches!(e, Release(_)),
        RefuseStatus => matches!(e, Status(_)),
        AdoptNamespace | ReuseInode | IgnoreSuperseded => !matches!(e, Crash | Reopen(..)),
    }
}
fn step(mut s: State, e: Event, f: Fault) -> State {
    if f == IgnoreOwner {
        s.record = "ours";
        s.netns = "ours";
    }
    s.verdict = "none";
    s.mutation = "none";
    s.reason = "none";
    let observed = match e {
        Reserve(v) | Write(v) | Release(v) | Status(v) => v,
        Crash | Reopen(..) => {
            s.reserves = 0;
            s.writes = 0;
            s.releases = 0;
            s.refusals = 0;
            if let Reopen(record, netns) = e {
                s.record = record;
                s.netns = if record == "absent" { "ours" } else { netns };
                let (baseline, applied) = match record {
                    "absent" | "unreadable" => (None, false),
                    "legacy" | "superseded" => (Some("0"), false),
                    _ => (Some("0"), true),
                };
                s.baseline = baseline;
                s.applied = applied;
                s.forwarding = if applied { "1" } else { "0" };
            }
            return s;
        }
    };
    let form = observe(s);
    let unprovable = is_unprovable(form);
    // A live foreign owner refuses before any write at all: nothing is adopted,
    // and no baseline is recorded for another slice's namespace.
    if form == "foreign" && !(f == AdoptRecord && matches!(e, Reserve(_) | Write(_))) {
        match e {
            Status(_) => {
                s.verdict = "foreign";
                s.reason = FOREIGN;
            }
            Release(_) => {
                s.verdict = "left";
                s.reason = FOREIGN;
                s.releases += 1;
            }
            _ => {
                s.verdict = "refused";
                s.reason = FOREIGN;
                s.refusals += 1;
            }
        }
        return s;
    }
    // The unprovable forms never mutate and never block a caller; only a
    // mutation that needs the record's owner refuses to write one it cannot
    // prove.
    let adopt = (unprovable
        && match f {
            AdoptUnprovable => matches!(e, Reserve(_) | Write(_) | Release(_)),
            DeleteUnprovable => matches!(e, Release(_)),
            AdoptNamespace => form == "foreign_namespace",
            ReuseInode => form == "foreign_namespace" && s.netns == "incarnation",
            IgnoreSuperseded => form == "superseded",
            _ => false,
        })
        || (f == AdoptRecord && form == "foreign" && matches!(e, Reserve(_) | Write(_)));
    if adopt {
        s.record = "ours";
        s.netns = "ours";
        s.baseline = Some(observed);
        s.forwarding = observed;
        s.applied = true;
        s.verdict = if matches!(e, Release(_)) { "absent" } else { "proceed" };
        s.mutation = if matches!(e, Release(_)) { "restored" } else { "written" };
        s.writes += 1;
        return s;
    }
    if unprovable {
        match e {
            Reserve(_) => {
                s.verdict = "pending";
                s.reason = kind_of(form);
            }
            Status(_) => {
                if f == RefuseStatus {
                    s.verdict = "refused";
                    s.reason = kind_of(form);
                    s.refusals += 1;
                } else {
                    s.verdict = if form == "superseded" { "debt" } else { "pending" };
                    s.reason = kind_of(form);
                }
            }
            Release(_) => {
                s.verdict = "left";
                s.reason = kind_of(form);
                s.releases += 1;
            }
            _ => {
                s.verdict = "pending";
                s.reason = kind_of(form);
            }
        }
        return s;
    }
    match e {
        Status(_) => {
            s.verdict = if s.baseline.is_some() { "debt" } else { "absent" };
        }
        Reserve(v) => {
            s.reserves += 1;
            s.verdict = "proceed";
            if s.baseline.is_none() || f == Overwrite {
                if s.baseline.is_none() {
                    s.forwarding = v;
                }
                s.record = "ours";
                s.netns = "ours";
                s.baseline = Some(v);
                s.mutation = "reserved";
            }
        }
        Write(_) => {
            if s.baseline.is_some() {
                s.applied = true;
                s.forwarding = "1";
                s.verdict = "proceed";
                s.writes += 1;
                s.mutation = "written";
            } else {
                s.reason = NO_BASELINE;
                s.verdict = "refused";
                s.refusals += 1;
            }
        }
        Release(_) => {
            s.releases += 1;
            if s.baseline.is_some() {
                s.mutation = if s.applied { "restored" } else { "cleared" };
                if s.applied {
                    s.forwarding = s.baseline.unwrap();
                }
                if f != KeepRecord {
                    s.baseline = None;
                    s.record = "absent";
                }
                s.applied = false;
            }
            s.verdict = "absent";
        }
        Crash | Reopen(..) => unreachable!(),
    }
    s
}

fn invariants(b: State, e: Event, a: State, mut fail: impl FnMut(Word)) {
    let call = !matches!(e, Crash | Reopen(..));
    let form = observe(b);
    let unprovable = is_unprovable(form);
    let mutated = (a.record, a.baseline, a.applied, a.forwarding) != (b.record, b.baseline, b.applied, b.forwarding);
    // A crash loses process state and keeps the durable record and the value.
    if matches!(e, Crash) {
        if (a.record, a.baseline, a.applied, a.forwarding) != (b.record, b.baseline, b.applied, b.forwarding) {
            fail("the_record_survives_a_crash");
        }
        return;
    }
    if !call {
        return;
    }
    // A read never mutates, for any form.
    if matches!(e, Status(_)) && (mutated || a.mutation != "none") {
        fail("status_never_mutates");
    }
    // The namespace is compared before the record's form or owner: a record from
    // another incarnation is not this namespace's however it names itself. The
    // path-found forms (absent, legacy, unreadable, superseded) carry no
    // namespace to compare; only a decoded record does.
    if form == "foreign_namespace" {
        if mutated {
            fail("a_cross_namespace_record_is_never_mutated");
            fail("a_non_owner_never_mutates_the_record");
        }
        if b.netns == "incarnation" && mutated {
            fail("a_reused_inode_is_not_this_namespace");
        }
        if a.reason != NS {
            fail("the_namespace_is_checked_before_the_owner");
        }
    }
    // A live foreign owner refuses a mutation before any write; a read reports
    // it and a release leaves it as found.
    if form == "foreign" {
        if mutated {
            fail("a_foreign_record_is_never_deleted_or_adopted");
            fail("a_live_foreign_owner_refuses_before_any_write");
            fail("a_non_owner_never_mutates_the_record");
        }
        if a.reason != FOREIGN {
            fail("a_refusal_names_which_form_it_found");
        }
        if matches!(e, Reserve(_) | Write(_)) && a.verdict != "refused" {
            fail("a_live_foreign_owner_refuses_before_any_write");
        }
        return;
    }
    // The four unprovable forms are evidence, not ownership: never adopted,
    // restored, rewritten or deleted, and never a stop-the-caller failure.
    if unprovable {
        if mutated {
            fail("an_unprovable_record_is_never_adopted_restored_or_written");
            fail("a_non_owner_never_mutates_the_record");
            if form == "superseded" {
                fail("a_superseded_record_is_never_adopted");
            }
        }
        if a.reason != kind_of(form) {
            fail("an_unprovable_record_is_reported_pending_not_refused");
        }
        if a.verdict == "refused" {
            fail("an_unprovable_record_is_reported_pending_not_refused");
        }
        if matches!(e, Reserve(_) | Write(_)) && a.verdict == "refused" {
            fail("an_unprovable_record_does_not_block_a_start");
        }
        if matches!(e, Status(_)) {
            let expected = if form == "superseded" { "debt" } else { "pending" };
            if a.verdict != expected {
                fail("an_unprovable_record_is_reported_pending_not_refused");
            }
            if form == "superseded" && a.verdict != "debt" {
                fail("a_superseded_record_is_a_debt_not_an_absence");
            }
        }
        if matches!(e, Release(_)) && mutated {
            fail("release_leaves_an_unprovable_record_as_found");
        }
        if matches!(e, Release(_)) && a.verdict != "left" {
            fail("release_leaves_an_unprovable_record_as_found");
        }
        return;
    }
    // No record at all: a reservation may create one, a write with no baseline
    // is refused, and a release is a pure observation.
    if b.record == "absent" {
        if matches!(e, Write(_)) && a.verdict != "refused" {
            fail("the_record_is_reserved_before_it_is_written");
        }
        if matches!(e, Reserve(_)) && a.baseline.is_none() {
            fail("the_record_is_reserved_before_it_is_written");
        }
        return;
    }
    // The record is this slice's own.
    if matches!(e, Write(_)) && a.mutation == "written" {
        if !a.applied {
            fail("the_record_is_reserved_before_it_is_written");
        }
        if b.baseline.is_none() {
            fail("the_record_is_reserved_before_it_is_written");
        }
    }
    if matches!(e, Reserve(_)) && b.baseline.is_some() && a.baseline != b.baseline {
        fail("the_first_observation_wins");
    }
    if matches!(e, Release(_)) {
        if a.record != "absent" || a.baseline.is_some() {
            fail("release_ends_the_record");
        }
        if b.applied {
            let expected = b.baseline.unwrap_or(b.forwarding);
            if a.mutation != "restored" || a.forwarding != expected {
                fail("release_restores_the_recorded_value");
            }
        }
    }
}

fn reachable(events: &[Event]) -> Vec<(State, Vec<Event>)> {
    let mut seen = HashSet::from([INITIAL]);
    let mut states = vec![(INITIAL, vec![])];
    let mut start = 0;
    for _ in 0..DEPTH {
        let end = states.len();
        for i in start..end {
            for &e in events {
                let next = oracle(states[i].0, e);
                if seen.insert(next) {
                    let mut trace = states[i].1.clone();
                    trace.push(e);
                    states.push((next, trace));
                }
            }
        }
        start = end;
    }
    states
}

fn walk(states: &[(State, Vec<Event>)], events: &[Event], fault: Fault, early_stop: bool) -> Value {
    let inputs: Vec<_> = events
        .iter()
        .copied()
        .filter(|&e| exercises(fault, e))
        .collect();
    let kinds: BTreeSet<_> = inputs.iter().map(|e| e.kind()).collect();
    let mut counts = BTreeMap::<Word, usize>::new();
    let mut failures = BTreeSet::new();
    let mut examples = Vec::new();
    let mut mismatches = 0;
    let mut pairs = 0;
    'states: for (s, trace) in states {
        for &e in &inputs {
            pairs += 1;
            *counts.entry(e.kind()).or_default() += 1;
            let expected = oracle(*s, e);
            let actual = step(*s, e, fault);
            let mut fail = |name: Word| {
                failures.insert(name);
                if examples.len() < 40 {
                    examples.push(json!({"invariant":name,"trace":trace.iter().map(|e|e.json()).collect::<Vec<_>>(),"event":e.json(),"expected":expected.json(),"actual":actual.json()}));
                }
            };
            if expected != actual {
                mismatches += 1;
                fail("model_matches_independent_oracle");
            }
            invariants(*s, e, actual, fail);
            if early_stop && !examples.is_empty() && counts.len() == kinds.len() {
                break 'states;
            }
        }
    }
    let declared = states.len() * inputs.len();
    let walked = pairs == declared && pairs > 0;
    let exercised = kinds.iter().all(|k| counts.contains_key(k));
    if fault != Normal {
        examples.truncate(2);
        return json!({
        "model":"forwarding_owner","status":if (early_stop||walked)&&exercised&&(mismatches>0||!failures.is_empty()){"passed"}else{"failed"},
        "mismatches":mismatches,"pairs":pairs,"declared_pairs":declared,"reachable_states":states.len(),
        "event_payloads":inputs.len(),"event_checks":counts,"seam_kinds":kinds,"seam_kinds_exercised":exercised,"counterexamples":examples
        });
    }
    let checks: BTreeMap<_, _> = INVARIANTS
        .into_iter()
        .chain(["differential_disabled"])
        .map(|k| (k, !failures.contains(k)))
        .collect();
    json!({"status":if walked&&failures.is_empty(){"passed"}else{"failed"},
"coverage":{"reachable_states":states.len(),"event_payloads":inputs.len(),"state_event_pairs":pairs,
"declared_state_event_pairs":declared,"event_checks":counts,"max_depth":DEPTH,"counterexamples_retained":examples.len(),
"matrix":{"walked":walked,"reason":if walked{"every reachable pair visited"}else{"incomplete matrix"}},
"differential":{"enabled":true,"pairs":pairs,"mismatches":mismatches,"mutants":[]}},
"invariants":checks,"counterexamples":examples})
}

pub fn check() -> Result<Value, String> {
    let events = events();
    let states = reachable(&events);
    let mut report = walk(&states, &events, Normal, false);
    let mut mutants = Vec::new();
    for (fault, name) in MUTANTS {
        let quick = walk(&states, &events, fault, true);
        let model = walk(&states, &events, fault, false);
        assert_eq!(quick["seam_kinds_exercised"], true, "{name}");
        assert_eq!(quick["status"], model["status"], "{name}: verdict");
        assert_eq!(
            quick["counterexamples"][0], model["counterexamples"][0],
            "{name}: first counterexample"
        );
        if model["status"] != "passed" {
            report["status"] = json!("failed");
        }
        mutants.push(json!({"mutant":name,"status":model["status"],"models":[model]}));
    }
    report["mutants"] = Value::Array(mutants);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_matrix_and_mutants() {
        let r = check().unwrap();
        assert_eq!(r["status"], "passed");
        let c = &r["coverage"];
        assert_eq!(c["reachable_states"], 177);
        assert_eq!(c["event_payloads"], 33);
        assert_eq!(c["state_event_pairs"], 5_841);
        assert_eq!(c["differential"]["mismatches"], 0);
        assert_eq!(r["counterexamples"], json!([]));
        assert_eq!(r["invariants"].as_object().unwrap().len(), 20);
        let mutants = r["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 10);
        let expected = [
            "unprovable-record-adopted",
            "unprovable-record-deleted",
            "unprovable-record-refused-by-status",
            "owner-identity-ignored",
            "foreign-record-adopted",
            "baseline-overwritten-by-retry",
            "release-keeps-record",
            "foreign-namespace-adopted",
            "reused-inode-adopted",
            "superseded-record-treated-as-absent",
        ];
        for (m, name) in mutants.iter().zip(expected) {
            assert_eq!(m["mutant"], name);
            assert_eq!(m["status"], "passed", "{m}");
            let model = &m["models"][0];
            assert_eq!(model["pairs"], model["declared_pairs"], "{m}");
            assert_eq!(model["seam_kinds_exercised"], true, "{m}");
            assert_ne!(
                model["counterexamples"][0]["actual"],
                model["counterexamples"][0]["expected"]
            );
        }
    }
    #[test]
    fn crash_preserves_unapplied_reservation() {
        let mut s = INITIAL;
        for event in [Release("1"), Reserve("1"), Reserve("0"), Crash] {
            s = step(s, event, Normal);
        }
        assert_eq!(s.baseline, Some("1"));
        assert!(!s.applied);
        assert_eq!(step(s, Release("0"), Normal).mutation, "cleared");
        assert_eq!(
            step(step(s, Write("0"), Normal), Release("0"), Normal).mutation,
            "restored"
        );
    }
    // The namespace is compared before the record's form: the same superseded
    // file is this namespace's debt in its own incarnation and another
    // namespace's record in a reused inode. Neither is adopted, and a read
    // reports both instead of failing the caller.
    #[test]
    fn namespace_precedes_superseded_debt() {
        for (ns, verdict, reason) in [("ours", "debt", SUPERSEDED), ("incarnation", "pending", NS)] {
            let s = step(INITIAL, Reopen("superseded", ns), Normal);
            let a = step(s, Status("1"), Normal);
            assert_eq!((a.verdict, a.reason), (verdict, reason));
        }
    }
    // An unprovable record is evidence: a start proceeds without it, a write
    // does not happen, a release leaves it byte-for-byte where it was, and no
    // call makes it a refusal.
    #[test]
    fn unprovable_record_is_left_as_found() {
        for (record, reason) in [
            ("foreign_namespace", NS),
            ("superseded", SUPERSEDED),
            ("legacy", LEGACY),
            ("unreadable", UNREADABLE),
        ] {
            let s = step(INITIAL, Reopen(record, "ours"), Normal);
            for event in [Reserve("1"), Write("1"), Release("1")] {
                let a = step(s, event, Normal);
                assert_ne!(a.verdict, "refused", "{record} {event:?}");
                assert_eq!(
                    (a.record, a.baseline, a.applied, a.forwarding),
                    (s.record, s.baseline, s.applied, s.forwarding),
                    "{record} {event:?}"
                );
                assert_eq!(a.reason, reason, "{record} {event:?}");
            }
            let a = step(s, Status("1"), Normal);
            assert_eq!(a.reason, reason);
            assert_ne!(a.verdict, "refused");
            if record != "superseded" {
                assert_ne!(a.verdict, "debt");
            } else {
                assert_eq!(a.verdict, "debt");
            }
        }
    }
    // A live foreign owner in this namespace is the one refusal, and it
    // happens before any write; a release leaves the record where it is.
    #[test]
    fn live_foreign_owner_refuses_without_writing() {
        let s = step(INITIAL, Reopen("foreign", "ours"), Normal);
        let refused = step(s, Reserve("1"), Normal);
        assert_eq!((refused.verdict, refused.reason), ("refused", FOREIGN));
        assert_eq!(step(s, Status("1"), Normal).verdict, "foreign");
        assert_eq!(
            (refused.record, refused.baseline, refused.applied, refused.forwarding),
            (s.record, s.baseline, s.applied, s.forwarding)
        );
        let released = step(s, Release("1"), Normal);
        assert_eq!((released.verdict, released.reason), ("left", FOREIGN));
        assert_eq!(
            (released.record, released.baseline, released.forwarding),
            (s.record, s.baseline, s.forwarding)
        );
    }
}
