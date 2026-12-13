//! Bounded DHCP dispatch model. Expired records persist until a frame replaces them.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
type Word = &'static str;
const A: Word = "client-a";
const B: Word = "client-b";
const POOL: [Word; 2] = ["pool-1", "pool-2"];
const OFFER: u8 = 2;
const LEASE: u8 = 3;
const QUARANTINE: u8 = 1;
const DEPTH: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Event {
    Discover(Word),
    PeerDiscover,
    Request(Word),
    Advance(u8),
    Decline,
    PeerDecline,
    Release,
}
use self::Event::*;
const EVENTS: [Event; 14] = [
    Discover("ok"),
    Discover("pool_exhausted"),
    Discover("lease_persist"),
    Decline,
    Release,
    PeerDecline,
    Request(POOL[0]),
    Request(POOL[1]),
    Request("pool-9"),
    Advance(0),
    Advance(1),
    Advance(2),
    Advance(3),
    PeerDiscover,
];
impl Event {
    fn kind(self) -> Word {
        match self {
            Discover(_) | PeerDiscover => "discover",
            Request(_) => "request",
            Advance(_) => "advance",
            Decline => "decline",
            PeerDecline => "peer_decline",
            Release => "release",
        }
    }
    fn value(self) -> Value {
        let kind = self.kind();
        match self {
            Discover(book) => json!({"kind":kind,"book":book}),
            PeerDiscover => json!({"kind":kind,"book":"ok","client":B}),
            Request(address) => json!({"kind":kind,"address":address}),
            Advance(now) => json!({"kind":kind,"now":now}),
            _ => json!({"kind":kind}),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Record {
    status: Word,
    address: Word,
    until: u8,
}
const EMPTY: Record = Record {
    status: "none",
    address: "",
    until: 0,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct State {
    now: u8,
    lease: Record,
    peer: Record,
    client: Word,
    event: Word,
    reply: Word,
    counter: Word,
    detail: Word,
}
const INITIAL: State = State {
    now: 0,
    lease: Record {
        status: "bound",
        address: POOL[0],
        until: 4,
    },
    peer: EMPTY,
    client: "none",
    event: "none",
    reply: "none",
    counter: "none",
    detail: "none",
};
impl State {
    fn out(self, client: Word, event: Word, reply: Word, counter: Word, detail: Word) -> Self {
        Self {
            client,
            event,
            reply,
            counter,
            detail,
            ..self
        }
    }
    fn value(self) -> Value {
        json!({"now":self.now,"lease":[self.lease.status,self.lease.address,self.lease.until],"peer":[self.peer.address,self.peer.status,self.peer.until],"last_client":self.client,"last_event":self.event,"last_reply":self.reply,"last_counter":self.counter,"last_detail":self.detail})
    }
    fn isolated(self) -> bool {
        self.lease.status == "quarantined" && self.now < self.lease.until
    }
    fn peer_detail(self, address: Word) -> Option<Word> {
        if self.peer.address.is_empty()
            || self.peer.address != address
            || self.now >= self.peer.until
        {
            None
        } else if self.peer.status == "quarantined" {
            Some("address_quarantined")
        } else {
            Some("address_in_use")
        }
    }
}

// Ordered contract rows. An address conflict takes priority over client isolation.
fn oracle(s: State, e: Event) -> State {
    let live = s.now < s.lease.until && matches!(s.lease.status, "bound" | "offered");
    let nak = |reason| s.out(A, "nak", "nak", "naks", reason);
    match e {
        Advance(now) if now > s.now => State {
            now,
            lease: s.lease,
            peer: s.peer,
            ..INITIAL
        },
        PeerDecline
            if !s.peer.address.is_empty()
                && s.now < s.peer.until
                && matches!(s.peer.status, "bound" | "quarantined") =>
        {
            State {
                peer: Record {
                    status: "quarantined",
                    until: s.now + QUARANTINE,
                    ..s.peer
                },
                ..s.out(B, "declined", "none", "none", "none")
            }
        }
        Advance(_) | PeerDecline => s,
        PeerDiscover => State {
            peer: Record {
                status: "bound",
                address: POOL[1],
                until: s.now + LEASE,
            },
            ..s.out(B, "offer", "offer", "offers", "none")
        },
        Discover(_) if s.isolated() => s.out(
            A,
            "quarantined",
            "none",
            "quarantined",
            "client_quarantined",
        ),
        Discover(book) if book != "ok" => s.out(A, "lease_error", "none", "lease_errors", book),
        Discover(_) => State {
            lease: if live {
                s.lease
            } else {
                Record {
                    status: "offered",
                    address: POOL[0],
                    until: s.now + OFFER,
                }
            },
            ..s.out(A, "offer", "offer", "offers", "none")
        },
        Request(addr) if !POOL.contains(&addr) => nak("address_not_in_pool"),
        Request(address) => match s.peer_detail(address) {
            Some(detail) => nak(detail),
            None if s.isolated() => nak("client_quarantined"),
            None => State {
                lease: Record {
                    status: "bound",
                    address,
                    until: s.now + LEASE,
                },
                ..s.out(A, "ack", "ack", "acks", "none")
            },
        },
        Decline | Release if !live => s.out(A, "none", "none", "none", "none"),
        Decline => State {
            lease: Record {
                status: "quarantined",
                until: s.now + QUARANTINE,
                ..s.lease
            },
            ..s.out(A, "declined", "none", "none", "none")
        },
        Release => State {
            lease: EMPTY,
            ..s.out(A, "released", "none", "none", "none")
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Offer,
    Nak,
    LeaseError,
    InUse,
    Block,
}
const MUTANTS: [(Fault, Word); 5] = [
    (Fault::Offer, "wire-offer-quarantined-client"),
    (Fault::Nak, "wire-quarantined-discover-naks"),
    (Fault::LeaseError, "wire-quarantine-counts-as-lease-error"),
    (Fault::InUse, "wire-peer-quarantine-reported-as-in-use"),
    (Fault::Block, "wire-peer-quarantine-blocks-own-client"),
];
// Executor updates records in place, independently of the oracle predicates.
fn step(mut s: State, e: Event, fault: Option<Fault>) -> State {
    let active = s.lease.until > s.now;
    let blocked = active && s.lease.status == "quarantined";
    match e {
        Advance(t) => {
            if t <= s.now {
                return s;
            }
            s.now = t;
            s.out("none", "none", "none", "none", "none")
        }
        PeerDecline => {
            if s.peer.until <= s.now
                || s.peer.address == ""
                || !matches!(s.peer.status, "bound" | "quarantined")
            {
                return s;
            }
            s.peer.status = "quarantined";
            s.peer.until = s.now + QUARANTINE;
            s.out(B, "declined", "none", "none", "none")
        }
        PeerDiscover => {
            s.peer = Record {
                address: POOL[1],
                until: s.now + LEASE,
                status: "bound",
            };
            s.out(B, "offer", "offer", "offers", "none")
        }
        Discover(book) => {
            if blocked {
                match fault {
                    Some(Fault::Offer) => return s.out(A, "offer", "offer", "offers", "none"),
                    Some(Fault::LeaseError) if book == "ok" => {
                        return s.out(
                            A,
                            "lease_error",
                            "none",
                            "lease_errors",
                            "client_quarantined",
                        );
                    }
                    Some(Fault::Nak) => {
                        return s.out(A, "nak", "nak", "naks", "client_quarantined");
                    }
                    _ => {}
                }
            }
            // The block mutant suppresses every local DISCOVER, even before a peer appears.
            if blocked || fault == Some(Fault::Block) {
                return s.out(
                    A,
                    "quarantined",
                    "none",
                    "quarantined",
                    "client_quarantined",
                );
            }
            if book != "ok" {
                return s.out(A, "lease_error", "none", "lease_errors", book);
            }
            if !active || !matches!(s.lease.status, "offered" | "bound") {
                s.lease = Record {
                    address: POOL[0],
                    status: "offered",
                    until: s.now + OFFER,
                };
            }
            s.out(A, "offer", "offer", "offers", "none")
        }
        Request(address) => {
            let reason = if !POOL.contains(&address) {
                "address_not_in_pool"
            } else if s.peer.address == address && s.peer.until > s.now {
                if s.peer.status == "quarantined" && fault != Some(Fault::InUse) {
                    "address_quarantined"
                } else {
                    "address_in_use"
                }
            } else if blocked {
                "client_quarantined"
            } else {
                s.lease = Record {
                    address,
                    status: "bound",
                    until: s.now + LEASE,
                };
                return s.out(A, "ack", "ack", "acks", "none");
            };
            s.out(A, "nak", "nak", "naks", reason)
        }
        Decline | Release => {
            if !active || !matches!(s.lease.status, "bound" | "offered") {
                return s.out(A, "none", "none", "none", "none");
            }
            if e == Release {
                s.lease = EMPTY;
                return s.out(A, "released", "none", "none", "none");
            }
            s.lease.status = "quarantined";
            s.lease.until = s.now + QUARANTINE;
            s.out(A, "declined", "none", "none", "none")
        }
    }
}

const RULES: [Word; 12] = [
    "quarantined_client_is_never_offered",
    "quarantined_client_discover_is_a_named_drop_without_a_reply",
    "quarantined_client_request_is_nak_client_quarantined",
    "no_offer_is_followed_by_a_client_quarantined_nak",
    "quarantine_counting_is_mutually_exclusive",
    "quarantine_never_counts_as_a_lease_error",
    "address_quarantine_is_reported_as_the_address_reason",
    "peer_quarantine_does_not_isolate_the_asking_client",
    "quarantine_expiry_restores_dispatch",
    "quarantine_does_not_consume_the_pool",
    "dhcp_wire_vocabulary_is_closed",
    "peer_records_have_declared_states",
];
fn invariants(before: State, e: Event, s: State, mut fail: impl FnMut(Word)) {
    if !matches!(
        s.event,
        "none" | "offer" | "ack" | "nak" | "quarantined" | "lease_error" | "declined" | "released"
    ) || !matches!(s.reply, "none" | "offer" | "nak" | "ack")
        || !matches!(
            s.counter,
            "none" | "offers" | "acks" | "naks" | "lease_errors" | "quarantined"
        )
        || !matches!(
            s.detail,
            "none"
                | "client_quarantined"
                | "address_quarantined"
                | "address_in_use"
                | "address_not_in_pool"
                | "pool_exhausted"
                | "lease_persist"
        )
        || !matches!(
            e.kind(),
            "discover" | "request" | "advance" | "decline" | "release" | "peer_decline"
        )
    {
        fail(RULES[10]);
    }
    if !matches!(s.peer.status, "none" | "bound" | "quarantined")
        || s.peer.address.is_empty() != (s.peer.status == "none")
    {
        fail(RULES[11]);
    }
    match e {
        Discover(_) if before.isolated() => {
            if s.event == "offer" {
                fail(RULES[0]);
            }
            if (s.event, s.reply, s.detail) != ("quarantined", "none", "client_quarantined") {
                fail(RULES[1]);
            }
        }
        Request(addr) => {
            if let Some(held) = before.peer_detail(addr) {
                if s.detail != held {
                    fail(RULES[6]);
                }
                if s.event != "nak" || s.counter != "naks" {
                    fail(RULES[6]);
                }
                if before.lease != s.lease {
                    fail(RULES[7]);
                }
            } else if before.isolated()
                && POOL.contains(&addr)
                && (s.event, s.reply, s.detail) != ("nak", "nak", "client_quarantined")
            {
                fail(RULES[2]);
            }
        }
        PeerDecline | PeerDiscover if before.lease != s.lease => fail(RULES[7]),
        _ => {}
    }
    if s.event == "offer" && s.client == A && s.isolated() {
        fail(RULES[3]);
    }
    if (s.counter == "quarantined") != (s.event == "quarantined") {
        fail(RULES[4]);
    }
    if s.counter == "quarantined" && matches!(s.event, "nak" | "offer" | "ack") {
        fail(RULES[4]);
    }
    if s.counter == "lease_errors" && s.detail == "client_quarantined" {
        fail(RULES[5]);
    }
    if e == Discover("ok")
        && before.lease.status == "quarantined"
        && before.now >= before.lease.until
        && s.event != "offer"
    {
        fail(RULES[8]);
    }
    if e == PeerDiscover && before.isolated() && s.event == "quarantined" {
        fail(RULES[9]);
    }
}

// Keep BFS insertion order for deterministic shortest replay traces.
fn reachable() -> Vec<(State, Vec<Event>)> {
    let mut seen = HashSet::from([INITIAL]);
    let mut states = vec![(INITIAL, vec![])];
    let mut start = 0;
    for _ in 0..DEPTH {
        let end = states.len();
        for i in start..end {
            for e in EVENTS {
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

#[derive(Default)]
struct Walk {
    pairs: usize,
    mismatches: usize,
    counts: BTreeMap<Word, usize>,
    violated: HashSet<Word>,
    examples: Vec<Value>,
}
fn walk(
    states: &[(State, Vec<Event>)],
    events: &[Event],
    fault: Option<Fault>,
    early_stop: bool,
) -> Walk {
    let kinds: HashSet<_> = events.iter().map(|event| event.kind()).collect();
    let mut w = Walk::default();
    for (s, trace) in states {
        for &event in events {
            w.pairs += 1;
            *w.counts.entry(event.kind()).or_default() += 1;
            let expected = oracle(*s, event);
            let actual = step(*s, event, fault);
            let mut record = |name: Word| {
                w.violated.insert(name);
                if w.examples.len() < 40 {
                    w.examples.push(json!({"invariant":name,"trace":trace.iter().map(|e|e.value()).collect::<Vec<_>>(),"event":event.value(),"expected":expected.value(),"actual":actual.value()}));
                }
            };
            if expected != actual {
                w.mismatches += 1;
                record("model_matches_independent_oracle");
            }
            invariants(*s, event, actual, record);
            if early_stop && !w.examples.is_empty() && w.counts.len() == kinds.len() {
                return w;
            }
        }
    }
    w
}

pub fn check() -> Result<Value, String> {
    let states = reachable();
    let n = states.len();
    let base = walk(&states, &EVENTS, None, false);
    let invariants: BTreeMap<_, _> = RULES
        .into_iter()
        .chain(["differential_disabled"])
        .map(|name| (name, !base.violated.contains(name)))
        .collect();
    let mut mutants = Vec::new();
    let mut passed = base.violated.is_empty() && base.pairs == n * EVENTS.len();
    for (fault, name) in MUTANTS {
        let kind = if fault == Fault::InUse {
            "request"
        } else {
            "discover"
        };
        let events: Vec<_> = EVENTS.into_iter().filter(|e| e.kind() == kind).collect();
        let quick = walk(&states, &events, Some(fault), true);
        let mut run = walk(&states, &events, Some(fault), false);
        assert!(quick.counts.contains_key(kind), "{name}");
        crate::same_mutant_verdict(
            name,
            quick.mismatches,
            &quick.examples,
            run.mismatches,
            &run.examples,
        );
        let exercised = run.counts.contains_key(kind);
        let killed = run.mismatches > 0 && exercised && run.pairs == n * events.len();
        passed &= killed;
        let status = if killed { "passed" } else { "failed" };
        run.examples.truncate(2);
        mutants.push(json!({"mutant":name,"status":status,"models":[{
"model":"dhcp_wire","status":status,"mismatches":run.mismatches,"pairs":run.pairs,"declared_pairs":n*events.len(),
"reachable_states":n,"event_payloads":events.len(),"event_checks":run.counts,"seam_kinds":[kind],
"seam_kinds_exercised":exercised,"counterexamples":run.examples}]}));
    }
    Ok(
        json!({"status":if passed{"passed"}else{"failed"},"invariants":invariants,"mutants":mutants,"counterexamples":base.examples,
"coverage":{"reachable_states":n,"event_payloads":EVENTS.len(),"state_event_pairs":base.pairs,"declared_state_event_pairs":n*EVENTS.len(),
"event_checks":base.counts,"max_depth":DEPTH,"counterexamples_retained":base.examples.len(),
"matrix":{"walked":base.pairs==n*EVENTS.len(),"reason":"every reachable pair visited"},
"differential":{"enabled":true,"pairs":base.pairs,"mismatches":base.mismatches,"mutants":[]}}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matrix_and_mutants() {
        let report = check().unwrap();
        assert_eq!(report["status"], "passed");
        let coverage = &report["coverage"];
        assert_eq!(coverage["reachable_states"], 779);
        assert_eq!(coverage["state_event_pairs"], 10906);
        assert_eq!(coverage["differential"]["mismatches"], 0);
        let mutants = report["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 5);
        for mutant in mutants {
            let m = &mutant["models"][0];
            assert_eq!(m["pairs"], m["declared_pairs"]);
            assert_eq!(
                m["counterexamples"][0]["invariant"],
                "model_matches_independent_oracle"
            );
            assert_ne!(
                m["counterexamples"][0]["actual"],
                m["counterexamples"][0]["expected"]
            );
        }
    }
    #[test]
    fn address_reason_precedes_client_and_expiry_allows_offer() {
        let s = [Decline, PeerDiscover, PeerDecline]
            .into_iter()
            .fold(INITIAL, |s, e| step(s, e, None));
        assert_eq!(
            step(s, Request(POOL[1]), None).detail,
            "address_quarantined"
        );
        assert_eq!(step(s, Request(POOL[0]), None).detail, "client_quarantined");
        assert_eq!(
            step(s, Discover("lease_persist"), None).counter,
            "quarantined"
        );
        let expired = step(s, Advance(1), None);
        assert_eq!(step(expired, Discover("ok"), None).reply, "offer");
    }
    #[test]
    fn offer_mutation_breaks_three_rules() {
        let s = oracle(INITIAL, Decline);
        let e = Discover("ok");
        let mut failures = vec![];
        invariants(s, e, step(s, e, Some(Fault::Offer)), |name| {
            failures.push(name)
        });
        assert_eq!(failures, [RULES[0], RULES[1], RULES[3]]);
    }
}
