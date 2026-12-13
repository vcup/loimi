//! Bounded model of the durable, namespace-scoped forwarding record.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Word = &'static str;
const DEPTH: usize = 3;
const NS: Word = "forwarding_foreign_namespace";
const UNREADABLE: Word = "forwarding_state_unreadable";
const SUPERSEDED: Word = "forwarding_state_no_namespace";
const REFUSALS: [(Word, Word); 4] = [
    ("foreign", "forwarding_foreign"),
    ("unreadable", UNREADABLE),
    ("legacy", "forwarding_legacy_baseline"),
    ("superseded", SUPERSEDED),
];
const INVARIANTS: [Word; 13] = [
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
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    owner: Word,
    netns: Word,
    baseline: Option<Word>,
    applied: bool,
    verdict: Word,
    mutation: Word,
    refusal: Word,
    reserves: u8,
    writes: u8,
    releases: u8,
    refusals: u8,
}
const INITIAL: State = State {
    owner: "ours",
    netns: "ours",
    baseline: Some("0"),
    applied: true,
    verdict: "absent",
    mutation: "none",
    refusal: "none",
    reserves: 0,
    writes: 0,
    releases: 0,
    refusals: 0,
};
impl State {
    fn json(self) -> Value {
        json!({"owner":self.owner,"netns":self.netns,"baseline":self.baseline,"applied":self.applied,"verdict":self.verdict,"mutation":self.mutation,"refusal":self.refusal,"reserves":self.reserves,"writes":self.writes,"releases":self.releases,"refusals":self.refusals})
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
            Reopen(owner, netns) => json!({"kind":"reopen","owner":owner,"netns":netns}),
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
    for owner in ["ours", "foreign", "unreadable", "legacy", "superseded"] {
        for ns in ["ours", "other", "boot", "incarnation"] {
            events.push(Reopen(owner, ns));
        }
    }
    events
}

// Declarative relation. Only this unmutated side generates reachable states.
fn oracle(s: State, e: Event) -> State {
    let clean = State {
        mutation: "none",
        refusal: "none",
        ..s
    };
    let refuse = |refusal| State {
        verdict: "refused",
        refusal,
        refusals: s.refusals + 1,
        ..clean
    };
    match e {
        Crash => State {
            owner: s.owner,
            netns: s.netns,
            baseline: s.baseline,
            applied: s.applied,
            ..INITIAL
        },
        Reopen(owner, netns) => {
            let baseline = if (owner, netns) == ("ours", "ours") {
                s.baseline
            } else {
                Some("0")
            };
            State {
                owner,
                netns,
                baseline,
                applied: baseline.is_some(),
                ..INITIAL
            }
        }
        _ if s.netns != "ours" => refuse(NS),
        Status(_) if s.owner == "superseded" => State {
            verdict: "debt",
            refusal: SUPERSEDED,
            ..clean
        },
        _ if s.owner != "ours" => refuse(match s.owner {
            "foreign" => "forwarding_foreign",
            "unreadable" => UNREADABLE,
            "legacy" => "forwarding_legacy_baseline",
            "superseded" => SUPERSEDED,
            _ => unreachable!(),
        }),
        Status(_) => State {
            verdict: if s.baseline.is_some() {
                "debt"
            } else {
                "absent"
            },
            ..clean
        },
        Reserve(v) => State {
            baseline: s.baseline.or(Some(v)),
            verdict: "proceed",
            mutation: if s.baseline.is_some() {
                "none"
            } else {
                "reserved"
            },
            reserves: s.reserves + 1,
            ..clean
        },
        Write(_) if s.baseline.is_none() => refuse(UNREADABLE),
        Write(_) => State {
            applied: true,
            verdict: "proceed",
            mutation: "written",
            writes: s.writes + 1,
            ..clean
        },
        Release(_) if s.baseline.is_none() => State {
            verdict: "absent",
            releases: s.releases + 1,
            ..clean
        },
        Release(_) => State {
            baseline: None,
            applied: false,
            verdict: "absent",
            mutation: if s.applied { "restored" } else { "cleared" },
            releases: s.releases + 1,
            ..clean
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
}
use Fault::*;
const MUTANTS: [(Fault, Word); 7] = [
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
        AdoptNamespace | ReuseInode | IgnoreSuperseded => !matches!(e, Crash | Reopen(..)),
    }
}

fn step(mut s: State, e: Event, f: Fault) -> State {
    if f == IgnoreOwner {
        s.owner = "ours";
    }
    s.mutation = "none";
    s.refusal = "none";
    s.verdict = "absent";
    let observed = match e {
        Reserve(v) | Write(v) | Release(v) | Status(v) => v,
        Crash | Reopen(..) => {
            s.reserves = 0;
            s.writes = 0;
            s.releases = 0;
            s.refusals = 0;
            if let Reopen(owner, ns) = e {
                s.owner = owner;
                s.netns = ns;
                if owner != "ours" || ns != "ours" {
                    s.baseline = Some("0");
                }
                s.applied = s.baseline.is_some();
            }
            return s;
        }
    };
    let foreign_ns = s.netns != "ours";
    let adopt = if foreign_ns {
        f == AdoptNamespace || (f == ReuseInode && s.netns == "incarnation")
    } else {
        f == AdoptRecord && s.owner == "foreign"
    };
    if adopt {
        s.owner = "ours";
        s.netns = "ours";
        s.baseline = Some(observed);
        s.applied = true;
        s.verdict = "proceed";
        s.mutation = "written";
        s.writes += 1;
        return s;
    }
    let hidden = s.owner == "superseded" && f == IgnoreSuperseded;
    if foreign_ns {
        s.refusal = NS;
    } else if s.owner != "ours" && !hidden {
        s.refusal = REFUSALS
            .iter()
            .find(|(owner, _)| *owner == s.owner)
            .unwrap()
            .1;
        if s.owner == "superseded" && matches!(e, Status(_)) {
            s.verdict = "debt";
            return s;
        }
    } else {
        match e {
            Status(_) => {
                if !hidden && s.baseline.is_some() {
                    s.verdict = "debt";
                }
            }
            Reserve(v) => {
                s.reserves += 1;
                s.verdict = "proceed";
                if hidden || s.baseline.is_none() || f == Overwrite {
                    s.baseline = Some(v);
                    s.mutation = "reserved";
                }
            }
            Write(_) => {
                if hidden {
                    s.baseline = Some("1");
                }
                if s.baseline.is_some() {
                    s.applied = true;
                    s.verdict = "proceed";
                    s.writes += 1;
                    s.mutation = "written";
                } else {
                    s.refusal = UNREADABLE;
                }
            }
            Release(_) => {
                s.releases += 1;
                if hidden || s.baseline.is_some() {
                    s.mutation = if !hidden && (s.applied || f == KeepRecord) {
                        "restored"
                    } else {
                        "cleared"
                    };
                    s.applied = false;
                    if f != KeepRecord {
                        s.baseline = None;
                    }
                }
            }
            Crash | Reopen(..) => unreachable!(),
        }
    }
    if s.refusal != "none" {
        s.verdict = "refused";
        s.refusals += 1;
    }
    s
}

fn invariants(b: State, e: Event, a: State, mut fail: impl FnMut(Word)) {
    let changed = (a.baseline, a.applied, a.mutation) != (b.baseline, b.applied, b.mutation);
    let call = !matches!(e, Crash | Reopen(..));
    if b.netns == "incarnation" && !matches!(a.mutation, "none" | "restored" | "cleared") {
        fail(INVARIANTS[4]);
    }
    if b.netns != "ours" {
        if changed {
            fail(INVARIANTS[2]);
        }
        if call && a.refusal != NS {
            fail(INVARIANTS[3]);
        }
        return;
    }
    if b.owner == "superseded" {
        if a.mutation != "none" {
            fail(INVARIANTS[5]);
        }
        if matches!(e, Status(_)) && a.verdict != "debt" {
            fail(INVARIANTS[6]);
        }
        return;
    }
    if b.owner != "ours" {
        if changed {
            fail(INVARIANTS[0]);
        }
        if call && !REFUSALS.iter().any(|&(_, word)| a.refusal == word) {
            fail(INVARIANTS[1]);
        }
        return;
    }
    if matches!(e, Status(_)) && a.mutation != "none" {
        fail(INVARIANTS[12]);
    }
    if matches!(e, Write(_)) && a.mutation == "written" {
        if !a.applied {
            fail(INVARIANTS[7]);
        }
        if b.baseline.is_none() {
            fail(INVARIANTS[7]);
        }
    }
    if matches!(e, Reserve(_)) && b.baseline.is_some() && a.baseline != b.baseline {
        fail(INVARIANTS[8]);
    }
    if a.baseline.is_none() && b.baseline.is_some() {
        if !matches!(e, Release(_)) {
            fail(INVARIANTS[10]);
        } else if b.applied && a.mutation != "restored" {
            fail(INVARIANTS[9]);
        }
    }
    if matches!(e, Release(_)) && b.applied && a.mutation == "restored" && a.baseline.is_some() {
        fail(INVARIANTS[10]);
    }
    if matches!(e, Crash) && (a.owner, a.baseline, a.applied) != (b.owner, b.baseline, b.applied) {
        fail(INVARIANTS[11]);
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
        "model":"forwarding_owner","status":if (early_stop||walked)&&exercised&&mismatches>0{"passed"}else{"failed"},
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
        assert_eq!(c["reachable_states"], 122);
        assert_eq!(c["event_payloads"], 29);
        assert_eq!(c["state_event_pairs"], 3538);
        assert_eq!(c["differential"]["mismatches"], 0);
        assert_eq!(r["invariants"].as_object().unwrap().len(), 14);
        let mutants = r["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 7);
        for m in mutants {
            let model = &m["models"][0];
            assert_eq!(model["pairs"], model["declared_pairs"]);
            assert_eq!(model["seam_kinds_exercised"], true);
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
    #[test]
    fn namespace_precedes_superseded_debt() {
        for (ns, verdict, reason) in [("ours", "debt", SUPERSEDED), ("incarnation", "refused", NS)]
        {
            let s = step(INITIAL, Reopen("superseded", ns), Normal);
            let a = step(s, Status("1"), Normal);
            assert_eq!((a.verdict, a.refusal), (verdict, reason));
        }
    }
}
