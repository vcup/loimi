//! Lease persistence regression tests. Slot order is client a,b,c.
//! Address 0 represents None, 3 is outside the two-address pool.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
type Book = [Option<(u8, &'static str, u8)>; 3];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    now: u8,
    leases: Book,
    persisted: Book,
    effect: &'static str,
    purged: bool,
    attempted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Status,
    Advance(u8),
    Open(&'static str),
    Offer,
    Request,
    Release,
    Decline,
}
use Kind::*;
#[derive(Clone, Copy, Debug)]
struct Event {
    kind: Kind,
    client: usize,
    address: u8,
    fail: bool,
}
fn events() -> Vec<Event> {
    let mut out = vec![];
    for kind in [
        Status,
        Advance(0),
        Advance(1),
        Advance(2),
        Advance(3),
        Open("absent"),
        Open("ok"),
        Open("corrupt"),
    ] {
        out.push(Event {
            kind,
            client: 0,
            address: 0,
            fail: false,
        });
    }
    for client in 0..3 {
        for address in [1, 2, 3, 0] {
            for fail in [false, true] {
                for kind in [Offer, Request, Release, Decline] {
                    out.push(Event {
                        kind,
                        client,
                        address,
                        fail,
                    });
                }
            }
        }
    }
    out
}
fn oracle(s: State, e: Event) -> State {
    let Event {
        kind,
        client: c,
        address: a,
        fail,
    } = e;
    let outcome = |effect| State {
        effect,
        attempted: false,
        ..s
    };
    let live = s.leases.map(|r| r.filter(|r| r.2 > s.now));
    let free = |addr| {
        !live
            .iter()
            .enumerate()
            .any(|(i, r)| i != c && r.is_some_and(|r| r.0 == addr))
    };
    let commit = |mut book: Book, entry, sweep| {
        book[c] = entry;
        if fail {
            State {
                attempted: true,
                ..outcome("error")
            }
        } else {
            State {
                leases: book,
                persisted: book,
                effect: "write",
                purged: sweep,
                attempted: true,
                ..s
            }
        }
    };
    match kind {
        Status => outcome("read"),
        Advance(t) => State {
            now: s.now.max(t),
            ..outcome("none")
        },
        Open("corrupt") => outcome("error"),
        Open("absent") => State {
            leases: [None; 3],
            persisted: [None; 3],
            ..outcome("memory-only")
        },
        Open(_) => State {
            leases: s
                .persisted
                .map(|r| r.filter(|r| r.2 > s.now && matches!(r.0, 1 | 2))),
            ..outcome("memory-only")
        },
        Offer => match live[c] {
            Some((_, "quarantined", _)) => outcome("quarantined"),
            Some((addr, k, t)) => commit(live, Some((addr, k, t.max(s.now + 2))), true),
            None => match [a, 1, 2]
                .into_iter()
                .find(|&x| matches!(x, 1 | 2) && free(x))
            {
                Some(x) => commit(live, Some((x, "offered", s.now + 2)), true),
                None => outcome("error"),
            },
        },
        Request if !matches!(a, 1 | 2) => outcome("error"),
        Request if !free(a) || matches!(live[c], Some((_, "quarantined", _))) => outcome("nak"),
        Request => commit(live, Some((a, "bound", s.now + 3)), true),
        Release | Decline if s.leases[c].map(|r| r.0) != Some(a) => outcome("noop"),
        Release => commit(s.leases, None, false),
        Decline => commit(s.leases, Some((a, "quarantined", s.now + 1)), false),
    }
}
fn step(mut s: State, e: Event, m: &str) -> State {
    let Event {
        kind,
        client: c,
        address: a,
        fail,
    } = e;
    s.attempted = false;
    let sweep = matches!(kind, Offer | Request);
    let mut b = s.leases;
    if sweep && m != "lease-expiry-ignored" {
        for slot in &mut b {
            if slot.is_some_and(|r| r.2 <= s.now) {
                *slot = None;
            }
        }
    }
    let mut held = [false; 4];
    for (i, r) in b.iter().enumerate() {
        if i != c
            && let Some(r) = r
        {
            held[r.0 as usize] = true;
        }
    }
    match kind {
        Status => {
            s.effect = "read";
            if m == "lease-status-writes-book" && b != [None; 3] {
                s.effect = "write";
                s.persisted = b;
                s.attempted = true;
            }
            if m == "lease-status-purges-memory" {
                s.leases = b.map(|r| r.filter(|r| r.2 > s.now));
            }
            return s;
        }
        Advance(t) => {
            if t > s.now {
                s.now = t;
            }
            s.effect = "none";
            return s;
        }
        Open(result) => {
            s.effect = "memory-only";
            if result == "corrupt" {
                s.effect = "error";
                if m != "lease-corrupt-file-reset" {
                    return s;
                }
            }
            if result != "ok" {
                s.persisted = [None; 3];
            }
            s.leases = s.persisted;
            for r in &mut s.leases {
                if m != "lease-restore-keeps-expired"
                    && r.is_some_and(|x| x.2 <= s.now || !(1..=2).contains(&x.0))
                {
                    *r = None;
                }
            }
            return s;
        }
        Offer => {
            if let Some((_, k, t)) = &mut b[c] {
                if *k != "quarantined" {
                    if m != "lease-renew-does-not-extend" {
                        *t = (*t).max(s.now + 2);
                    }
                } else if m != "lease-quarantined-client-offered" {
                    s.effect = "quarantined";
                    return s;
                } else {
                    b[c] = None;
                }
            }
            if b[c].is_none() {
                let mut addr = if (1..=2).contains(&a) { a } else { 1 };
                if m != "lease-offer-grants-held-address" && held[addr as usize] {
                    addr = 3 - addr;
                    if held[addr as usize] {
                        s.effect = "error";
                        return s;
                    }
                }
                b[c] = Some((addr, "offered", s.now + 2));
            }
        }
        Request => {
            if m != "lease-no-pool-check" && !(1..=2).contains(&a) {
                s.effect = "error";
                return s;
            }
            if (held[a as usize] && m != "lease-request-accepts-held-address")
                || b[c].is_some_and(|r| r.1 == "quarantined")
            {
                s.effect = "nak";
                return s;
            }
            let window = if m == "lease-bound-uses-offer-window" {
                2
            } else {
                3
            };
            b[c] = Some((a, "bound", s.now + window));
        }
        Release | Decline => {
            if !b[c].is_some_and(|r| r.0 == a) && m != "lease-decline-quarantines-unknown" {
                s.effect = "noop";
                return s;
            }
            if m != "lease-release-keeps-record" {
                b[c] = if kind == Decline && m != "lease-decline-no-quarantine" {
                    Some((a, "quarantined", s.now + 1))
                } else {
                    None
                };
            }
        }
    }
    s.attempted = true;
    if fail && m != "lease-persist-failure-visible" {
        s.effect = "error";
        return s;
    }
    s.effect = "write";
    s.purged = sweep;
    s.leases = b;
    if m != "lease-persist-failure-visible" {
        s.persisted = b;
    }
    s
}
const RULES: [&str; 16] = [
    "clock_never_goes_backwards",
    "status_never_mutates_the_book",
    "corrupt_file_preserves_the_book",
    "restore_drops_expired_and_out_of_pool",
    "memory_matches_file_after_commit",
    "persist_failure_is_invisible_and_named",
    "expired_records_leave_on_the_next_mutation",
    "live_leases_hold_distinct_addresses",
    "lease_states_are_declared",
    "offer_never_grants_an_address_held_by_another_client",
    "offer_extension_never_shortens_the_window",
    "request_binds_the_requested_address_with_the_lease_window",
    "request_refuses_only_unleaseable_held_or_quarantined",
    "release_removes_the_record",
    "decline_quarantines_with_the_quarantine_window",
    "unknown_release_or_decline_creates_nothing",
];
const MUTANTS: [&str; 15] = [
    "lease-persist-failure-visible",
    "lease-status-writes-book",
    "lease-status-purges-memory",
    "lease-release-keeps-record",
    "lease-decline-no-quarantine",
    "lease-decline-quarantines-unknown",
    "lease-expiry-ignored",
    "lease-corrupt-file-reset",
    "lease-restore-keeps-expired",
    "lease-offer-grants-held-address",
    "lease-request-accepts-held-address",
    "lease-renew-does-not-extend",
    "lease-bound-uses-offer-window",
    "lease-no-pool-check",
    "lease-quarantined-client-offered",
];
fn violations(s: State, e: Event, t: State) -> Vec<&'static str> {
    let Event {
        kind,
        client: c,
        address: a,
        fail,
    } = e;
    let mut v = Vec::new();
    let changed = t.leases != s.leases || t.persisted != s.persisted;
    if t.now < s.now {
        v.push(RULES[0]);
    }
    match kind {
        Status if changed => v.push(RULES[1]),
        Open("corrupt") if changed => v.push(RULES[2]),
        Open("ok") => {
            for r in t.leases.iter().flatten() {
                if r.2 <= t.now || !matches!(r.0, 1 | 2) {
                    v.push(RULES[3]);
                }
            }
        }
        _ => {}
    }
    if matches!(kind, Status | Open(_) | Advance(_)) {
        return v;
    }
    let write = t.effect == "write";
    if !fail && write && t.leases != t.persisted {
        v.push(RULES[4]);
    }
    if fail && t.attempted {
        if t.effect != "error" {
            v.push(RULES[5]);
        }
        if t.leases != s.leases {
            v.push(RULES[5]);
        }
    }
    if write && t.purged && t.leases.iter().flatten().any(|r| r.2 <= t.now) {
        v.push(RULES[6]);
    }
    let mut seen = 0;
    for r in t.leases.iter().flatten().filter(|r| r.2 > t.now) {
        if seen & (1 << r.0) != 0 {
            v.push(RULES[7]);
            break;
        }
        seen |= 1 << r.0;
    }
    if t.leases
        .iter()
        .flatten()
        .any(|r| !matches!(r.1, "bound" | "offered" | "quarantined"))
    {
        v.push(RULES[8]);
    }
    let mine = t.leases[c];
    let previous = s.leases[c].filter(|r| r.2 > s.now);
    let held = |addr, include_quarantine| {
        s.leases.iter().enumerate().any(|(i, r)| {
            i != c
                && r.is_some_and(|r| {
                    r.0 == addr && r.2 > s.now && (include_quarantine || r.1 != "quarantined")
                })
        })
    };
    match kind {
        Offer if write => {
            if mine.is_none_or(|r| held(r.0, false)) {
                v.push(RULES[9]);
            }
            if let (Some(old), Some(new)) = (previous, mine)
                && old.1 != "quarantined"
                && new.0 == old.0
                && new.2 < old.2.max(s.now + 2)
            {
                v.push(RULES[10]);
            }
        }
        Request if write && mine != Some((a, "bound", t.now + 3)) => v.push(RULES[11]),
        Request
            if t.effect == "nak"
                && matches!(a, 1 | 2)
                && !held(a, true)
                && !matches!(previous, Some((_, "quarantined", _))) =>
        {
            v.push(RULES[12])
        }
        Release if write && mine.is_some_and(|r| r.0 == a) => v.push(RULES[13]),
        Decline if write && mine != Some((a, "quarantined", t.now + 1)) => v.push(RULES[14]),
        Release | Decline if t.effect == "noop" && changed => v.push(RULES[15]),
        _ => {}
    }
    v
}
fn exercises(m: &str, e: Event) -> bool {
    let k = e.kind;
    match m {
        "lease-persist-failure-visible" => e.fail,
        "lease-status-writes-book" | "lease-status-purges-memory" => k == Status,
        "lease-expiry-ignored" => matches!(k, Status | Offer | Request),
        "lease-corrupt-file-reset" => k == Open("corrupt"),
        "lease-restore-keeps-expired" => k == Open("ok"),
        "lease-release-keeps-record" => k == Release && !e.fail,
        "lease-decline-no-quarantine" | "lease-decline-quarantines-unknown" => k == Decline,
        "lease-offer-grants-held-address" | "lease-renew-does-not-extend" => k == Offer && !e.fail,
        "lease-request-accepts-held-address" | "lease-bound-uses-offer-window" => {
            k == Request && !e.fail
        }
        "lease-no-pool-check" => k == Request && e.address == 3,
        "lease-quarantined-client-offered" => k == Offer,
        _ => false,
    }
}
impl Event {
    fn name(self) -> &'static str {
        match self.kind {
            Status => "lease_status",
            Advance(_) => "lease_advance",
            Open(_) => "lease_open",
            Offer => "lease_offer",
            Request => "lease_request",
            Release => "lease_release",
            Decline => "lease_decline",
        }
    }
    fn value(self) -> Value {
        let kind = self.name();
        match self.kind {
            Status => json!({"kind":kind}),
            Advance(t) => json!({"kind":kind,"now":t}),
            Open(o) => json!({"kind":kind,"outcome":o}),
            _ => {
                json!({"kind":kind,"client":(["client-a","client-b","client-c"][self.client]),"address":address(self.address),"save":if self.fail{"fail"}else{"ok"}})
            }
        }
    }
}
fn address(a: u8) -> Option<&'static str> {
    [None, Some("pool-1"), Some("pool-2"), Some("pool-3")][a as usize]
}
fn value(s: State) -> Value {
    let book = |b: Book| {
        b.into_iter()
            .enumerate()
            .filter_map(|(i, r)| {
                r.map(|(a, k, t)| {
                    json!([(["client-a", "client-b", "client-c"][i]), address(a), k, t])
                })
            })
            .collect::<Vec<_>>()
    };
    json!({"now":s.now,"effect":s.effect,"leases":book(s.leases),"persisted":book(s.persisted),"purged":s.purged,"attempted":s.attempted})
}
pub fn check() -> Result<Value, String> {
    let initial = State {
        now: 0,
        leases: [None; 3],
        persisted: [
            Some((2, "bound", 4)),
            Some((1, "bound", 0)),
            Some((3, "bound", 4)),
        ],
        effect: "none",
        purged: false,
        attempted: false,
    };
    let events = events();
    let mut seen = HashSet::from([initial]);
    let mut states = vec![(initial, Vec::<Event>::new())];
    // The vector preserves discovery and shortest trace order regardless of hash seed.
    let mut start = 0;
    for _ in 0..7 {
        let stop = states.len();
        for i in start..stop {
            for &e in &events {
                let next = oracle(states[i].0, e);
                if seen.insert(next) {
                    let mut trace = states[i].1.clone();
                    trace.push(e);
                    states.push((next, trace));
                }
            }
        }
        start = stop;
    }
    if states.len() != 19294 || events.len() != 104 {
        return Err(format!(
            "lease coverage changed: {} x {}",
            states.len(),
            events.len()
        ));
    }
    let mut pairs = 0;
    let mut counts = BTreeMap::new();
    for (s, trace) in &states {
        for &e in &events {
            pairs += 1;
            *counts.entry(e.name()).or_insert(0) += 1;
            let expected = oracle(*s, e);
            let actual = step(*s, e, "");
            let failures = violations(*s, e, actual);
            if expected != actual || !failures.is_empty() {
                return Err(format!(
                    "lease mismatch {trace:?} {e:?} {expected:?} {actual:?} {failures:?}"
                ));
            }
        }
    }
    let mut mutants = vec![];
    for m in MUTANTS {
        let seam: Vec<_> = events
            .iter()
            .copied()
            .filter(|&e| exercises(m, e))
            .collect();
        let mut missing: HashSet<_> = seam.iter().map(|e| e.name()).collect();
        let mut quick = None;
        let mut quick_pairs = 0;
        let mut quick_mismatches = 0;
        'quick: for (s, trace) in &states {
            for &e in &seam {
                quick_pairs += 1;
                missing.remove(e.name());
                let expected = oracle(*s, e);
                let actual = step(*s, e, m);
                let failures = violations(*s, e, actual);
                let first = if actual != expected {
                    quick_mismatches += 1;
                    Some("model_matches_independent_oracle")
                } else {
                    failures.into_iter().next()
                };
                if let Some(rule) = first {
                    quick.get_or_insert_with(|| lease_witness(rule, trace, e, expected, actual));
                }
                if quick.is_some() && missing.is_empty() {
                    break 'quick;
                }
            }
        }
        let mut checked = 0;
        let mut mismatches = 0;
        let mut witnesses = vec![];
        let mut event_checks = BTreeMap::new();
        for (s, trace) in &states {
            for &e in &seam {
                checked += 1;
                *event_checks.entry(e.name()).or_insert(0) += 1;
                let expected = oracle(*s, e);
                let actual = step(*s, e, m);
                let mut failures = violations(*s, e, actual);
                if actual != expected {
                    mismatches += 1;
                    failures.insert(0, "model_matches_independent_oracle");
                }
                for rule in failures.into_iter().take(40 - witnesses.len()) {
                    witnesses.push(lease_witness(rule, trace, e, expected, actual));
                }
            }
        }
        assert_eq!(checked, states.len() * seam.len());
        crate::same_mutant_verdict(
            m,
            quick_mismatches,
            quick.as_slice(),
            mismatches,
            &witnesses,
        );
        if !missing.is_empty() || mismatches == 0 {
            return Err(format!("lease mutant survived or incomplete: {m}"));
        }
        mutants.push(json!({"mutant":m,"status":"passed","pairs":checked,"early_pairs":quick_pairs,"mismatches":mismatches,"counterexamples":witnesses,"event_checks":event_checks}));
    }
    Ok(
        json!({"model":"lease_book","status":"passed","coverage":{"declared_state_event_pairs":states.len()*events.len(),"counterexamples_retained":0,"matrix":{"walked":true,"reason":"every reachable pair visited"},"max_depth":7,"state_event_pairs":pairs,"reachable_states":states.len(),"event_payloads":events.len(),"event_checks":counts,"differential":{"enabled":true,"pairs":pairs,"mismatches":0,"mutants":[]}},"invariants":RULES.into_iter().chain(["differential_disabled"]).map(|r|(r,true)).collect::<BTreeMap<_,_>>(),"counterexamples":[],"mutants":mutants}),
    )
}
fn lease_witness(
    rule: &str,
    trace: &[Event],
    event: Event,
    expected: State,
    actual: State,
) -> Value {
    json!({"invariant":rule,"event":event.value(),"trace":trace.iter().copied().map(Event::value).collect::<Vec<_>>(),"expected":value(expected),"actual":value(actual)})
}

#[test]
fn lan_lease_reference() {
    let r = check().unwrap();
    assert_eq!(r["coverage"]["state_event_pairs"], 2_006_576);
    let ms = r["mutants"].as_array().unwrap();
    assert_eq!(ms.len(), 15);
    for (m, n) in ms
        .iter()
        .zip([4, 7, 104, 74, 147, 1, 5053, 1, 1, 78, 78, 721, 1, 1, 2257])
    {
        assert_eq!(m["early_pairs"], n, "{}", m["mutant"]);
    }
}
