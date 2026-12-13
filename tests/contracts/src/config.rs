//! LAN configuration gate: path identity, namespace ownership and inode reuse.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

type Label = &'static str;
const DEPTH: usize = 2;
const SPELLINGS: [Label; 2] = ["absolute", "relative"];
const DIRS: [Label; 2] = ["a", "b"];
const NAMESPACES: [Label; 3] = ["a", "b", "c"];
const REFUSAL: Label = "config_lan_lease_path_relative";
// Literal contract tables. The executor constructs paths independently.
const IDENTITIES: [Label; 2] = ["lock:/run/loimi/leases.toml", "lock:lan-leases.toml"];
const FILES: [[Label; 2]; 2] = [
    ["/run/loimi/leases.toml", "/run/loimi/leases.toml"],
    [
        "/srv/loimi-a/lan-leases.toml",
        "/srv/loimi-b/lan-leases.toml",
    ],
];
const RECORDS: [Label; 3] = [
    "/run/loimi/forwarding-4026533011-14330.toml",
    "/run/loimi/forwarding-4026533012-14331.toml",
    "/run/loimi/forwarding-4026533011-14336.toml",
];
const INODES: [Label; 3] = ["4026533011", "4026533012", "4026533011"];
const COOKIES: [Label; 3] = ["14330", "14331", "14336"];

#[derive(Clone, Copy, Debug)]
enum Event {
    Validate {
        spelling: usize,
        dir: usize,
        ns: usize,
    },
    Status,
}
impl Event {
    fn kind(self) -> Label {
        match self {
            Self::Validate { .. } => "validate",
            Self::Status => "status",
        }
    }
    fn image(self) -> Value {
        match self {
            Self::Validate { spelling, dir, ns } => {
                json!({"kind":self.kind(),"spelling":SPELLINGS[spelling],"workdir":DIRS[dir],"netns":NAMESPACES[ns]})
            }
            Self::Status => json!({"kind":self.kind()}),
        }
    }
}
fn events() -> Vec<Event> {
    let mut all = Vec::new();
    for spelling in 0..SPELLINGS.len() {
        for dir in 0..DIRS.len() {
            for ns in 0..NAMESPACES.len() {
                all.push(Event::Validate { spelling, dir, ns });
            }
        }
    }
    all.push(Event::Status);
    all
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct State {
    spelling: usize,
    dir: usize,
    ns: usize,
    identity: String,
    file: String,
    record: String,
    verdict: Label,
    reason: Label,
    plan: bool,
    observations: usize,
    refusals: usize,
}
impl State {
    fn initial() -> Self {
        Self {
            spelling: 0,
            dir: 0,
            ns: 0,
            identity: IDENTITIES[0].into(),
            file: FILES[0][0].into(),
            record: RECORDS[0].into(),
            verdict: "accepted",
            reason: "none",
            plan: true,
            observations: 0,
            refusals: 0,
        }
    }
    fn image(&self) -> Value {
        json!({"spelling":SPELLINGS[self.spelling],"workdir":DIRS[self.dir],"netns":NAMESPACES[self.ns],"identity":self.identity,"file":self.file,"record_path":self.record,"verdict":self.verdict,"reason":self.reason,"plan_exists":self.plan,"observations":self.observations,"refusals":self.refusals})
    }
}

fn oracle(s: &State, event: Event) -> State {
    match event {
        Event::Status => State {
            observations: s.observations + 1,
            plan: s.verdict == "accepted",
            ..s.clone()
        },
        Event::Validate { spelling, dir, ns } => {
            // A refusal leaves the previous namespace and record untouched.
            let accepted = spelling == 0;
            let owner = if accepted { ns } else { s.ns };
            State {
                spelling,
                dir,
                ns: owner,
                identity: IDENTITIES[spelling].into(),
                file: FILES[spelling][dir].into(),
                record: if accepted {
                    RECORDS[owner].into()
                } else {
                    s.record.clone()
                },
                verdict: if accepted { "accepted" } else { "refused" },
                reason: if accepted { "none" } else { REFUSAL },
                plan: accepted,
                observations: s.observations,
                refusals: s.refusals + usize::from(!accepted),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mutant {
    AcceptRelative,
    KeepPlan,
    WrongNamespace,
    IgnoreCookie,
}
use self::Mutant::*;
const MUTANTS: [(Mutant, Label); 4] = [
    (AcceptRelative, "lease-path-relative-accepted"),
    (KeepPlan, "lease-path-plan-outlives-refusal"),
    (WrongNamespace, "record-path-from-another-namespace"),
    (IgnoreCookie, "record-path-ignores-incarnation"),
];
impl Mutant {
    fn exercises(self, event: Event) -> bool {
        match event {
            Event::Status => false,
            Event::Validate { spelling, .. } => match self {
                AcceptRelative | KeepPlan => SPELLINGS[spelling] == "relative",
                WrongNamespace | IgnoreCookie => SPELLINGS[spelling] == "absolute",
            },
        }
    }
}

fn step(s: &State, event: Event, mutant: Option<Mutant>) -> State {
    let mut out = s.clone();
    let Event::Validate { spelling, dir, ns } = event else {
        out.observations += 1;
        out.plan = out.verdict == "accepted";
        return out;
    };
    out.spelling = spelling;
    out.dir = dir;
    let path = if SPELLINGS[spelling] == "absolute" {
        "/run/loimi/leases.toml"
    } else {
        "lan-leases.toml"
    };
    out.identity = format!("lock:{path}");
    out.file = if path.starts_with('/') {
        path.into()
    } else {
        format!("/srv/loimi-{}/{path}", DIRS[dir])
    };
    if !path.starts_with('/') && mutant != Some(AcceptRelative) {
        out.verdict = "refused";
        out.reason = REFUSAL;
        out.plan = mutant == Some(KeepPlan);
        out.refusals += 1;
        return out;
    }
    out.verdict = "accepted";
    out.reason = "none";
    out.plan = true;
    if path.starts_with('/') {
        out.ns = ns;
        let owner = if mutant == Some(WrongNamespace) {
            0
        } else {
            ns
        };
        let inode = INODES[owner];
        out.record = if mutant == Some(IgnoreCookie) {
            format!("/run/loimi/forwarding-{inode}.toml")
        } else {
            format!("/run/loimi/forwarding-{inode}-{}.toml", COOKIES[owner])
        };
    }
    out
}

type Node = (State, Vec<Event>);
fn reachable(events: &[Event]) -> Vec<Node> {
    let mut nodes = vec![(State::initial(), Vec::new())];
    let mut seen = HashSet::from([nodes[0].0.clone()]);
    let mut start = 0;
    for _ in 0..DEPTH {
        let end = nodes.len();
        for i in start..end {
            for &event in events {
                let next = oracle(&nodes[i].0, event);
                if seen.insert(next.clone()) {
                    let mut trace = nodes[i].1.clone();
                    trace.push(event);
                    nodes.push((next, trace));
                }
            }
        }
        start = end;
    }
    nodes
}

fn checks(s: &State) -> [(Label, bool); 11] {
    let valid = s.spelling < SPELLINGS.len()
        && s.dir < DIRS.len()
        && s.ns < NAMESPACES.len()
        && matches!(s.verdict, "accepted" | "refused")
        && matches!(s.reason, "none" | REFUSAL);
    let absolute = s.spelling == 0;
    let accepted = s.verdict == "accepted";
    let refused = s.verdict == "refused";
    let files = FILES[s.spelling];
    let mut distinct = true;
    let mut distinct_reused = true;
    for (i, record) in RECORDS.iter().enumerate() {
        for j in 0..i {
            if *record == RECORDS[j] {
                distinct = false;
                if INODES[i] == INODES[j] {
                    distinct_reused = false;
                }
            }
        }
    }
    [
        ("config_vocabulary_is_closed", valid),
        (
            "lease_path_is_absolute_when_a_plan_exists",
            !s.plan || absolute,
        ),
        (
            "a_relative_spelling_never_becomes_an_identity",
            (!accepted || absolute) && (!refused || s.reason == REFUSAL),
        ),
        (
            "a_refused_configuration_publishes_no_plan",
            !refused || !s.plan,
        ),
        (
            "identity_is_the_declared_function_of_the_spelling",
            s.identity == IDENTITIES[s.spelling],
        ),
        (
            "file_is_the_declared_function_of_the_spelling_and_workdir",
            s.file == files[s.dir],
        ),
        (
            "identity_determines_the_file_or_the_gate_refuses",
            !s.plan || !accepted || files.iter().all(|f| *f == files[0]),
        ),
        (
            "the_record_path_is_the_declared_function_of_the_namespace",
            !s.plan || s.record == RECORDS[s.ns],
        ),
        (
            "two_namespaces_never_share_one_default_record",
            !s.plan || distinct,
        ),
        (
            "two_incarnations_of_one_inode_never_share_a_default_record",
            !s.plan || distinct_reused,
        ),
        (
            "the_incarnation_cookie_is_in_the_default_record_name",
            !s.plan || s.record.contains(COOKIES[s.ns]),
        ),
    ]
}

#[derive(Default)]
struct Matrix {
    pairs: usize,
    mismatches: usize,
    counts: BTreeMap<Label, usize>,
    invariants: BTreeMap<Label, bool>,
    examples: Vec<Value>,
}
fn walk(nodes: &[Node], events: &[Event], mutant: Option<Mutant>, early_stop: bool) -> Matrix {
    let kinds: std::collections::BTreeSet<_> = events.iter().map(|event| event.kind()).collect();
    let mut report = Matrix::default();
    for (state, trace) in nodes {
        for &event in events {
            report.pairs += 1;
            *report.counts.entry(event.kind()).or_default() += 1;
            let expected = oracle(state, event);
            let actual = step(state, event, mutant);
            let mut retain = |name: Label| {
                if report.examples.len() < if mutant.is_some() { 2 } else { 40 } {
                    report.examples.push(json!({"invariant":name,"trace":trace.iter().map(|e|e.image()).collect::<Vec<_>>(),"event":event.image(),"expected":expected.image(),"actual":actual.image()}));
                }
            };
            if actual != expected {
                report.mismatches += 1;
                retain("model_matches_independent_oracle");
            }
            for (name, holds) in checks(&actual) {
                *report.invariants.entry(name).or_insert(true) &= holds;
                if !holds {
                    retain(name);
                }
            }
            if early_stop && !report.examples.is_empty() && report.counts.len() == kinds.len() {
                return report;
            }
        }
    }
    report.invariants.insert(
        "differential_disabled",
        report.pairs > 0 && report.pairs == nodes.len() * events.len(),
    );
    report
}

pub fn check() -> Result<Value, String> {
    let events = events();
    let nodes = reachable(&events);
    let base = walk(&nodes, &events, None, false);
    let declared = nodes.len() * events.len();
    let walked = base.pairs == declared && declared > 0;
    let mut passed = walked && base.examples.is_empty();
    let mut mutants = Vec::new();
    for (mutant, name) in MUTANTS {
        let triggers: Vec<_> = events
            .iter()
            .copied()
            .filter(|&e| mutant.exercises(e))
            .collect();
        let quick = walk(&nodes, &triggers, Some(mutant), true);
        let run = walk(&nodes, &triggers, Some(mutant), false);
        assert!(quick.counts.keys().eq(run.counts.keys()), "{name}");
        crate::same_mutant_verdict(
            name,
            quick.mismatches,
            &quick.examples,
            run.mismatches,
            &run.examples,
        );
        let kinds: std::collections::BTreeSet<_> = triggers.iter().map(|e| e.kind()).collect();
        let exercised = !kinds.is_empty() && kinds.iter().all(|k| run.counts.contains_key(k));
        let killed = run.mismatches > 0 && exercised && run.pairs == nodes.len() * triggers.len();
        passed &= killed;
        let status = if killed { "passed" } else { "failed" };
        mutants.push(json!({"mutant":name,"status":status,"models":[{
 "model":"config_gate","status":status,"mismatches":run.mismatches,"pairs":run.pairs,"declared_pairs":nodes.len()*triggers.len(),
 "reachable_states":nodes.len(),"event_payloads":triggers.len(),"event_checks":run.counts,"seam_kinds":kinds,"seam_kinds_exercised":exercised,"counterexamples":run.examples}]}));
    }
    Ok(json!({"status":if passed{"passed"}else{"failed"},
 "coverage":{"reachable_states":nodes.len(),"event_payloads":events.len(),"state_event_pairs":base.pairs,"declared_state_event_pairs":declared,
 "event_checks":base.counts,"max_depth":DEPTH,"counterexamples_retained":base.examples.len(),
 "matrix":{"walked":walked,"reason":if walked{"every reachable pair visited"}else{"incomplete matrix"}},
 "differential":{"enabled":true,"pairs":base.pairs,"mismatches":base.mismatches,"mutants":[]}},
 "invariants":base.invariants,"counterexamples":base.examples,"mutants":mutants}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_matrix_and_mutants() {
        let r = check().unwrap();
        assert_eq!(r["status"], "passed");
        let c = &r["coverage"];
        assert_eq!(c["reachable_states"], 29);
        assert_eq!(c["event_payloads"], 13);
        assert_eq!(c["state_event_pairs"], 377);
        assert_eq!(c["event_checks"], json!({"validate":348,"status":29}));
        assert_eq!(c["differential"]["mismatches"], 0);
        assert_eq!(r["invariants"].as_object().unwrap().len(), 12);
        assert_eq!(r["counterexamples"], json!([]));
        let mutants = r["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 4);
        for (m, n) in mutants.iter().zip([174, 174, 116, 174]) {
            let model = &m["models"][0];
            assert_eq!(model["pairs"], 174);
            assert_eq!(model["mismatches"], n);
            assert_eq!(
                model["counterexamples"][0]["invariant"],
                "model_matches_independent_oracle"
            );
            assert_ne!(
                model["counterexamples"][0]["actual"],
                model["counterexamples"][0]["expected"]
            );
        }
    }
    #[test]
    fn contract_detects_drift_without_differential() {
        let mut s = State::initial();
        s.identity.push_str("/a");
        s.file.push_str("/b");
        s.record = RECORDS[2].into();
        let failures: Vec<_> = checks(&s)
            .into_iter()
            .filter_map(|(name, ok)| (!ok).then_some(name))
            .collect();
        assert_eq!(
            failures,
            [
                "identity_is_the_declared_function_of_the_spelling",
                "file_is_the_declared_function_of_the_spelling_and_workdir",
                "the_record_path_is_the_declared_function_of_the_namespace",
                "the_incarnation_cookie_is_in_the_default_record_name"
            ]
        );
    }
    #[test]
    fn status_cannot_revive_a_refused_plan() {
        let live = step(
            &State::initial(),
            Event::Validate {
                spelling: 0,
                dir: 0,
                ns: 2,
            },
            None,
        );
        let refused = step(
            &live,
            Event::Validate {
                spelling: 1,
                dir: 1,
                ns: 0,
            },
            None,
        );
        let read = step(&refused, Event::Status, None);
        assert_eq!(read.ns, 2);
        assert_eq!(read.record, live.record);
        assert!(!read.plan);
        assert_eq!((read.observations, read.refusals), (1, 1));
    }
}
