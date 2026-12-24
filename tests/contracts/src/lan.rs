//! Lease-book persistence and per-record restore. Slot order is client a,b,c.
//! Event address 0 means none; 1..=3 are the pool, 4 is a valid address outside
//! the pool and 5 is text that is not an address.
//!
//! Two failure domains (see `leases.rs` module docs): a file that cannot be
//! parsed or carries an unknown version is `lease_corrupt` and restores nothing;
//! one bad or colliding record is isolated while every valid record around it
//! is restored. A collision never picks a side: every participant is isolated,
//! and collisions are decided over the records that survive expiry and the pool
//! check.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const CLIENTS: usize = 3;
const POOL: [u8; 3] = [1, 2, 3];
const OUT_OF_POOL: u8 = 4;
const MALFORMED: u8 = 5;
const MAX_ROWS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Lease {
    address: u8,
    state: &'static str,
    expiry: u8,
}
type Book = [Option<Lease>; CLIENTS];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Row {
    /// 0..=2 client a,b,c; 3 an empty identity; 4 an oversized one.
    client: u8,
    /// 1..=3 pool, 4 outside the pool, 5 an address that does not parse.
    address: u8,
    state: &'static str,
    expiry: u8,
}
impl Row {
    fn value(self) -> Value {
        json!({"client":client_name(self.client),"address":address(self.address),"state":self.state,"expires_at":self.expiry})
    }
}

/// Persisted file content as read at open, fixed size so state stays `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Persisted {
    len: u8,
    rows: [Row; MAX_ROWS],
}
impl Persisted {
    fn empty() -> Self {
        Self {
            len: 0,
            rows: [row(0, 1, "bound", 0); MAX_ROWS],
        }
    }
    fn of(rows: &[Row]) -> Self {
        let mut out = Self::empty();
        out.len = rows.len() as u8;
        for (slot, r) in out.rows.iter_mut().zip(rows.iter()) {
            *slot = *r;
        }
        out
    }
    fn iter(&self) -> impl Iterator<Item = Row> + '_ {
        self.rows[..self.len as usize].iter().copied()
    }
}
const SEEDS: [&str; 8] = [
    "dup-address",
    "dup-client",
    "invalid-state",
    "invalid-address",
    "empty-client",
    "oversized-client",
    "dup-expired",
    "mixed",
];
fn is_seed(outcome: &'static str) -> bool {
    SEEDS.contains(&outcome)
}
fn is_restore(outcome: &'static str) -> bool {
    outcome == "ok" || is_seed(outcome)
}
fn row(client: u8, address: u8, state: &'static str, expiry: u8) -> Row {
    Row { client, address, state, expiry }
}
/// Raw file content each defect seed stands for, before the open. A restore
/// isolates the bad rows and leaves the file exactly as it was.
fn seed_rows(kind: &'static str) -> Persisted {
    Persisted::of(&match kind {
        "dup-address" => vec![row(0, 1, "offered", 4), row(1, 1, "bound", 4), row(2, 2, "bound", 4)],
        "dup-client" => vec![row(0, 1, "bound", 4), row(0, 2, "bound", 4), row(2, 3, "bound", 4)],
        "invalid-state" => vec![row(0, 1, "mystery", 4), row(2, 2, "bound", 4)],
        "invalid-address" => vec![row(0, MALFORMED, "bound", 4), row(2, 2, "bound", 4)],
        "empty-client" => vec![row(3, 1, "bound", 4), row(2, 2, "bound", 4)],
        "oversized-client" => vec![row(4, 1, "bound", 4), row(2, 2, "bound", 4)],
        "dup-expired" => vec![row(0, 1, "bound", 0), row(1, 1, "bound", 4), row(2, 2, "bound", 4)],
        "mixed" => vec![
            row(0, 1, "mystery", 4),
            row(1, 1, "bound", 4),
            row(1, 2, "bound", 4),
            row(2, OUT_OF_POOL, "bound", 4),
            row(0, 3, "bound", 4),
        ],
        _ => unreachable!("only seeds reach here"),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    now: u8,
    leases: Book,
    persisted: Persisted,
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
    let mut kinds = vec![
        Status,
        Advance(0),
        Advance(1),
        Advance(2),
        Advance(3),
        Open("absent"),
        Open("ok"),
        Open("corrupt"),
    ];
    for seed in SEEDS {
        kinds.push(Open(seed));
    }
    for kind in kinds {
        out.push(Event { kind, client: 0, address: 0, fail: false });
    }
    for client in 0..3 {
        for address in [1, 2, 3, 4, 0] {
            for fail in [false, true] {
                for kind in [Offer, Request, Release, Decline] {
                    out.push(Event { kind, client, address, fail });
                }
            }
        }
    }
    out
}

// Which persisted rows are candidates for restore: fields this server could
// have written, alive at `now`, and inside the configured pool.
fn field_valid(r: Row) -> bool {
    r.client < CLIENTS as u8
        && matches!(r.state, "offered" | "bound" | "quarantined")
        && matches!(r.address, 1..=4)
}
fn restore(persisted: Persisted, now: u8) -> Book {
    let candidates: Vec<Row> = persisted
        .iter()
        .filter(|r| field_valid(*r))
        .filter(|r| r.expiry > now)
        .filter(|r| r.address != OUT_OF_POOL)
        .collect();
    let mut book: Book = [None; CLIENTS];
    for r in &candidates {
        let client_dup = candidates.iter().filter(|x| x.client == r.client).count() > 1;
        let address_dup = candidates.iter().filter(|x| x.address == r.address).count() > 1;
        if client_dup || address_dup {
            continue;
        }
        book[r.client as usize] = Some(Lease {
            address: r.address,
            state: r.state,
            expiry: r.expiry,
        });
    }
    book
}
fn rows_of(book: Book) -> Persisted {
    let rows: Vec<Row> = book
        .iter()
        .enumerate()
        .filter_map(|(client, lease)| {
            lease.map(|lease| Row {
                client: client as u8,
                address: lease.address,
                state: lease.state,
                expiry: lease.expiry,
            })
        })
        .collect();
    Persisted::of(&rows)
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
    let live = s.leases.map(|r| r.filter(|r| r.expiry > s.now));
    let free = |addr| {
        !live
            .iter()
            .enumerate()
            .any(|(i, r)| i != c && r.is_some_and(|r| r.address == addr))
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
                persisted: rows_of(book),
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
            leases: [None; CLIENTS],
            persisted: Persisted::empty(),
            ..outcome("memory-only")
        },
        Open(seed) if is_seed(seed) => {
            let persisted = seed_rows(seed);
            State {
                leases: restore(persisted, s.now),
                persisted,
                ..outcome("memory-only")
            }
        }
        Open(_) => State {
            leases: restore(s.persisted, s.now),
            ..outcome("memory-only")
        },
        Offer => match live[c] {
            Some(lease) if lease.state == "quarantined" => outcome("quarantined"),
            Some(lease) => commit(
                live,
                Some(Lease {
                    expiry: lease.expiry.max(s.now + 2),
                    ..lease
                }),
                true,
            ),
            None => match [a, 1, 2, 3]
                .into_iter()
                .find(|&x| POOL.contains(&x) && free(x))
            {
                Some(x) => commit(
                    live,
                    Some(Lease {
                        address: x,
                        state: "offered",
                        expiry: s.now + 2,
                    }),
                    true,
                ),
                None => outcome("error"),
            },
        },
        Request if !POOL.contains(&a) => outcome("error"),
        Request if !free(a) || matches!(live[c], Some(lease) if lease.state == "quarantined") => {
            outcome("nak")
        }
        Request => commit(
            live,
            Some(Lease {
                address: a,
                state: "bound",
                expiry: s.now + 3,
            }),
            true,
        ),
        Release | Decline if s.leases[c].map(|r| r.address) != Some(a) => outcome("noop"),
        Release => commit(s.leases, None, false),
        Decline => commit(
            s.leases,
            Some(Lease {
                address: a,
                state: "quarantined",
                expiry: s.now + 1,
            }),
            false,
        ),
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
            if slot.is_some_and(|r| r.expiry <= s.now) {
                *slot = None;
            }
        }
    }
    let mut held = [false; 8];
    for (i, r) in b.iter().enumerate() {
        if i != c
            && let Some(r) = r
        {
            held[r.address as usize] = true;
        }
    }
    match kind {
        Status => {
            s.effect = "read";
            if m == "lease-status-writes-book" && b != [None; CLIENTS] {
                s.effect = "write";
                s.persisted = rows_of(b);
                s.attempted = true;
            }
            if m == "lease-status-purges-memory" {
                s.leases = b.map(|r| r.filter(|r| r.expiry > s.now));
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
            match result {
                "corrupt" => {
                    s.effect = "error";
                    if m == "lease-corrupt-file-reset" {
                        s.leases = [None; CLIENTS];
                        s.persisted = Persisted::empty();
                    }
                    return s;
                }
                "absent" => {
                    s.leases = [None; CLIENTS];
                    s.persisted = Persisted::empty();
                    return s;
                }
                seed if is_seed(seed) => {
                    s.persisted = seed_rows(seed);
                }
                _ => {}
            }
            let rows = s.persisted;
            let mut candidates: Vec<Row> = Vec::new();
            for r in rows.iter() {
                let state_ok = matches!(r.state, "offered" | "bound" | "quarantined")
                    || m == "lease-restore-accepts-invalid-state";
                let known = r.client < CLIENTS as u8
                    && state_ok
                    && matches!(r.address, 1..=OUT_OF_POOL);
                if !known {
                    continue;
                }
                if m != "lease-restore-keeps-expired" && r.expiry <= s.now {
                    continue;
                }
                if r.address == OUT_OF_POOL {
                    continue;
                }
                candidates.push(r);
            }
            let counted: Vec<Row> = if m == "lease-duplicate-checks-expired-records" {
                rows.iter()
                    .filter(|r| {
                        r.client < CLIENTS as u8
                            && matches!(r.state, "offered" | "bound" | "quarantined")
                            && (1..=OUT_OF_POOL).contains(&r.address)
                    })
                    .collect()
            } else {
                candidates.clone()
            };
            let any_duplicate = counted.iter().any(|r| {
                counted.iter().filter(|x| x.client == r.client).count() > 1
                    || counted.iter().filter(|x| x.address == r.address).count() > 1
            });
            if m == "lease-restore-drops-valid-on-duplicate" && any_duplicate {
                s.leases = [None; CLIENTS];
                return s;
            }
            let mut book: Book = [None; CLIENTS];
            for r in &candidates {
                let client_dup = counted.iter().filter(|x| x.client == r.client).count() > 1
                    && m != "lease-restore-accepts-duplicate-client";
                let address_dup = counted.iter().filter(|x| x.address == r.address).count() > 1
                    && m != "lease-restore-accepts-duplicate-address";
                if client_dup || address_dup {
                    continue;
                }
                book[r.client as usize] = Some(Lease {
                    address: r.address,
                    state: r.state,
                    expiry: r.expiry,
                });
            }
            s.leases = book;
            return s;
        }
        Offer => {
            if let Some(lease) = &mut b[c] {
                if lease.state != "quarantined" {
                    if m != "lease-renew-does-not-extend" {
                        lease.expiry = lease.expiry.max(s.now + 2);
                    }
                } else if m != "lease-quarantined-client-offered" {
                    s.effect = "quarantined";
                    return s;
                } else {
                    b[c] = None;
                }
            }
            if b[c].is_none() {
                let chosen = if m == "lease-offer-grants-held-address" {
                    Some(if POOL.contains(&a) { a } else { 1 })
                } else {
                    [a, 1, 2, 3]
                        .into_iter()
                        .find(|&x| POOL.contains(&x) && !held[x as usize])
                };
                match chosen {
                    Some(address) => {
                        b[c] = Some(Lease {
                            address,
                            state: "offered",
                            expiry: s.now + 2,
                        })
                    }
                    None => {
                        s.effect = "error";
                        return s;
                    }
                }
            }
        }
        Request => {
            if m != "lease-no-pool-check" && !POOL.contains(&a) {
                s.effect = "error";
                return s;
            }
            if (held[a as usize] && m != "lease-request-accepts-held-address")
                || b[c].is_some_and(|r| r.state == "quarantined")
            {
                s.effect = "nak";
                return s;
            }
            let window = if m == "lease-bound-uses-offer-window" {
                2
            } else {
                3
            };
            b[c] = Some(Lease {
                address: a,
                state: "bound",
                expiry: s.now + window,
            });
        }
        Release | Decline => {
            if !b[c].is_some_and(|r| r.address == a) && m != "lease-decline-quarantines-unknown" {
                s.effect = "noop";
                return s;
            }
            if m != "lease-release-keeps-record" {
                b[c] = if kind == Decline && m != "lease-decline-no-quarantine" {
                    Some(Lease {
                        address: a,
                        state: "quarantined",
                        expiry: s.now + 1,
                    })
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
    s.persisted = rows_of(b);
    s.leases = b;
    s
}
const RULES: [&str; 23] = [
    "clock_never_goes_backwards",
    "status_never_mutates_the_book",
    "corrupt_file_preserves_the_book",
    "absent_file_opens_an_empty_book",
    "restore_never_fails_a_record_defect",
    "restore_never_reseats_or_invents_a_record",
    "restore_keeps_every_valid_record",
    "restore_isolates_every_duplicate_participant",
    "restore_drops_invalid_records",
    "restore_drops_expired_and_out_of_pool",
    "a_dropped_record_does_not_taint_a_live_duplicate",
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
const MUTANTS: [&str; 20] = [
    "lease-persist-failure-visible",
    "lease-status-writes-book",
    "lease-status-purges-memory",
    "lease-release-keeps-record",
    "lease-decline-no-quarantine",
    "lease-decline-quarantines-unknown",
    "lease-expiry-ignored",
    "lease-corrupt-file-reset",
    "lease-restore-keeps-expired",
    "lease-restore-accepts-invalid-state",
    "lease-restore-accepts-duplicate-address",
    "lease-restore-accepts-duplicate-client",
    "lease-restore-drops-valid-on-duplicate",
    "lease-duplicate-checks-expired-records",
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
        v.push("clock_never_goes_backwards");
    }
    match kind {
        Status if changed || t.attempted || t.effect != "read" => {
            v.push("status_never_mutates_the_book")
        }
        Open("corrupt") => {
            if changed || t.attempted || t.effect != "error" {
                v.push("corrupt_file_preserves_the_book");
            }
            return v;
        }
        Open("absent") => {
            if t.leases != [None; CLIENTS] || t.persisted != Persisted::empty() {
                v.push("absent_file_opens_an_empty_book");
            }
            return v;
        }
        Open(outcome) if is_restore(outcome) => {
            if t.effect == "error" {
                v.push("restore_never_fails_a_record_defect");
            }
            // Every lease must be a row the file held, with the same identity,
            // address, state and expiry: never a reseat or an invented record.
            for (slot, lease) in t.leases.iter().enumerate() {
                let Some(lease) = lease else { continue };
                let source = t.persisted.iter().find(|r| {
                    r.client as usize == slot
                        && r.address == lease.address
                        && r.state == lease.state
                        && r.expiry == lease.expiry
                });
                match source {
                    None => v.push("restore_never_reseats_or_invents_a_record"),
                    Some(r) => {
                        let valid = r.client < CLIENTS as u8
                            && matches!(r.state, "offered" | "bound" | "quarantined")
                            && POOL.contains(&r.address)
                            && r.expiry > t.now;
                        if !valid {
                            v.push("restore_drops_invalid_records");
                        }
                    }
                }
            }
            if t.leases
                .iter()
                .flatten()
                .any(|lease| lease.expiry <= t.now || !POOL.contains(&lease.address))
            {
                v.push("restore_drops_expired_and_out_of_pool");
            }
            // Collision analysis over the records that survive field, expiry
            // and pool checks: every participant of a collision is absent, every
            // surviving non-participant is present, and a peer already dropped
            // by an earlier filter does not taint the live record.
            let candidates: Vec<Row> = t
                .persisted
                .iter()
                .filter(|r| {
                    r.client < CLIENTS as u8
                        && matches!(r.state, "offered" | "bound" | "quarantined")
                        && POOL.contains(&r.address)
                        && r.expiry > t.now
                })
                .collect();
            for r in &candidates {
                let client_dup =
                    candidates.iter().filter(|x| x.client == r.client).count() > 1;
                let address_dup =
                    candidates.iter().filter(|x| x.address == r.address).count() > 1;
                let duplicate = client_dup || address_dup;
                let present = t.leases[r.client as usize].is_some();
                if duplicate && present {
                    v.push("restore_isolates_every_duplicate_participant");
                }
                if duplicate {
                    continue;
                }
                let expected = Some(Lease {
                    address: r.address,
                    state: r.state,
                    expiry: r.expiry,
                });
                if t.leases[r.client as usize] != expected {
                    v.push("restore_keeps_every_valid_record");
                }
                let dropped_peer = t.persisted.iter().any(|x| {
                    let valid = x.client < CLIENTS as u8
                        && matches!(x.state, "offered" | "bound" | "quarantined")
                        && POOL.contains(&x.address)
                        && x.expiry > t.now;
                    !valid && (x.client == r.client || x.address == r.address)
                });
                if dropped_peer && t.leases[r.client as usize] != expected {
                    v.push("a_dropped_record_does_not_taint_a_live_duplicate");
                }
            }
            return v;
        }
        _ => {}
    }
    if matches!(kind, Open(_) | Advance(_)) {
        return v;
    }
    let write = t.effect == "write";
    if !fail && write && t.persisted != rows_of(t.leases) {
        v.push("memory_matches_file_after_commit");
    }
    if fail && t.attempted {
        if t.effect != "error" {
            v.push("persist_failure_is_invisible_and_named");
        }
        if t.leases != s.leases || t.persisted != s.persisted {
            v.push("persist_failure_is_invisible_and_named");
        }
    }
    if write && t.purged && t.leases.iter().flatten().any(|r| r.expiry <= t.now) {
        v.push("expired_records_leave_on_the_next_mutation");
    }
    let mut seen = 0u8;
    for r in t.leases.iter().flatten().filter(|r| r.expiry > t.now) {
        if seen & (1 << r.address) != 0 {
            v.push("live_leases_hold_distinct_addresses");
            break;
        }
        seen |= 1 << r.address;
    }
    if t.leases
        .iter()
        .flatten()
        .any(|r| !matches!(r.state, "bound" | "offered" | "quarantined"))
    {
        v.push("lease_states_are_declared");
    }
    let mine = t.leases[c];
    let previous = s.leases[c].filter(|r| r.expiry > s.now);
    let held = |addr, include_quarantine| {
        s.leases.iter().enumerate().any(|(i, r)| {
            i != c
                && r.is_some_and(|r| {
                    r.address == addr
                        && r.expiry > s.now
                        && (include_quarantine || r.state != "quarantined")
                })
        })
    };
    match kind {
        Offer if write => {
            if mine.is_none_or(|r| held(r.address, false)) {
                v.push("offer_never_grants_an_address_held_by_another_client");
            }
            if let (Some(old), Some(new)) = (previous, mine)
                && old.state != "quarantined"
                && new.address == old.address
                && new.expiry < old.expiry.max(s.now + 2)
            {
                v.push("offer_extension_never_shortens_the_window");
            }
        }
        Request
            if write
                && mine
                    != Some(Lease {
                        address: a,
                        state: "bound",
                        expiry: t.now + 3,
                    }) =>
        {
            v.push("request_binds_the_requested_address_with_the_lease_window");
        }
        Request
            if t.effect == "nak"
                && POOL.contains(&a)
                && !held(a, true)
                && !matches!(previous, Some(lease) if lease.state == "quarantined") =>
        {
            v.push("request_refuses_only_unleaseable_held_or_quarantined");
        }
        Release if write && mine.is_some_and(|r| r.address == a) => {
            v.push("release_removes_the_record");
        }
        Decline
            if write
                && mine
                    != Some(Lease {
                        address: a,
                        state: "quarantined",
                        expiry: t.now + 1,
                    }) =>
        {
            v.push("decline_quarantines_with_the_quarantine_window");
        }
        Release | Decline if t.effect == "noop" && changed => {
            v.push("unknown_release_or_decline_creates_nothing");
        }
        _ => {}
    }
    v
}
fn exercises(m: &str, e: Event) -> bool {
    let k = e.kind;
    match m {
        "lease-persist-failure-visible" => e.fail,
        "lease-status-writes-book" | "lease-status-purges-memory" => k == Status,
        "lease-expiry-ignored" => matches!(k, Offer | Request),
        "lease-corrupt-file-reset" => k == Open("corrupt"),
        "lease-restore-keeps-expired" => matches!(k, Open(o) if is_restore(o)),
        "lease-restore-accepts-invalid-state" => k == Open("invalid-state"),
        "lease-restore-accepts-duplicate-address" => k == Open("dup-address"),
        "lease-restore-accepts-duplicate-client" => k == Open("dup-client"),
        "lease-restore-drops-valid-on-duplicate" => {
            matches!(k, Open("dup-address") | Open("dup-client") | Open("mixed"))
        }
        "lease-duplicate-checks-expired-records" => k == Open("dup-expired"),
        "lease-release-keeps-record" => k == Release && !e.fail,
        "lease-decline-no-quarantine" | "lease-decline-quarantines-unknown" => k == Decline,
        "lease-offer-grants-held-address" | "lease-renew-does-not-extend" => {
            k == Offer && !e.fail
        }
        "lease-request-accepts-held-address" | "lease-bound-uses-offer-window" => {
            k == Request && !e.fail
        }
        "lease-no-pool-check" => k == Request && e.address == OUT_OF_POOL,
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
                json!({"kind":kind,"client":client_name(self.client as u8),"address":address(self.address),"save":if self.fail{"fail"}else{"ok"}})
            }
        }
    }
}
fn client_name(client: u8) -> Option<&'static str> {
    [
        Some("client-a"),
        Some("client-b"),
        Some("client-c"),
        Some("empty"),
        Some("oversized"),
    ][client as usize]
}
fn address(a: u8) -> Option<&'static str> {
    [
        Some("none"),
        Some("pool-1"),
        Some("pool-2"),
        Some("pool-3"),
        Some("outside-pool"),
        Some("malformed"),
    ][a as usize]
}
fn value(s: State) -> Value {
    let book = |b: Book| {
        b.into_iter()
            .enumerate()
            .filter_map(|(i, r)| {
                r.map(|lease| {
                    json!([client_name(i as u8), address(lease.address), lease.state, lease.expiry])
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "now": s.now,
        "effect": s.effect,
        "leases": book(s.leases),
        "persisted": s.persisted.iter().map(|r| r.value()).collect::<Vec<_>>(),
        "purged": s.purged,
        "attempted": s.attempted,
    })
}
pub fn check() -> Result<Value, String> {
    let initial = State {
        now: 0,
        leases: [None; CLIENTS],
        persisted: Persisted::of(&[
            row(0, 2, "bound", 4),
            row(1, 1, "bound", 0),
            row(2, OUT_OF_POOL, "bound", 4),
        ]),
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
    Ok(json!({
        "model": "lease_book",
        "status": "passed",
        "coverage": {
            "declared_state_event_pairs": states.len() * events.len(),
            "counterexamples_retained": 0,
            "matrix": {"walked": true, "reason": "every reachable pair visited"},
            "max_depth": 7,
            "state_event_pairs": pairs,
            "reachable_states": states.len(),
            "event_payloads": events.len(),
            "event_checks": counts,
            "differential": {"enabled": true, "pairs": pairs, "mismatches": 0, "mutants": []},
        },
        "invariants": RULES.into_iter().chain(["differential_disabled"]).map(|r| (r, true)).collect::<BTreeMap<_, _>>(),
        "counterexamples": [],
        "mutants": mutants,
    }))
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
    let coverage = &r["coverage"];
    assert_eq!(coverage["reachable_states"], 155_945);
    assert_eq!(coverage["event_payloads"], 136);
    assert_eq!(coverage["state_event_pairs"], 21_208_520);
    assert_eq!(coverage["declared_state_event_pairs"], 21_208_520);
    assert_eq!(coverage["matrix"]["walked"], true);
    assert_eq!(coverage["event_checks"]["lease_open"], 1_715_395);
    assert_eq!(coverage["event_checks"]["lease_advance"], 623_780);
    assert_eq!(coverage["event_checks"]["lease_offer"], 4_678_350);
    assert_eq!(coverage["event_checks"]["lease_request"], 4_678_350);
    assert_eq!(coverage["event_checks"]["lease_release"], 4_678_350);
    assert_eq!(coverage["event_checks"]["lease_decline"], 4_678_350);
    assert_eq!(coverage["event_checks"]["lease_status"], 155_945);
    assert_eq!(coverage["differential"]["mismatches"], 0);
    assert_eq!(coverage["counterexamples_retained"], 0);
    assert_eq!(r["counterexamples"], json!([]));
    assert_eq!(r["status"], "passed");
    let invariants = r["invariants"].as_object().unwrap();
    assert_eq!(invariants.len(), 24);
    assert!(invariants.values().all(|v| v == true));
    let ms = r["mutants"].as_array().unwrap();
    assert_eq!(ms.len(), 20);
    // Early-pair counts are the seam size each mutant was killed after. They are
    // frozen so a seam that stops exercising a reachable path fails here rather
    // than silently weakening a kill.
    let expected = [
        ("lease-persist-failure-visible", 4),
        ("lease-status-writes-book", 7),
        ("lease-status-purges-memory", 275),
        ("lease-release-keeps-record", 92),
        ("lease-decline-no-quarantine", 183),
        ("lease-decline-quarantines-unknown", 1),
        ("lease-expiry-ignored", 16_445),
        ("lease-corrupt-file-reset", 1),
        ("lease-restore-keeps-expired", 1),
        ("lease-restore-accepts-invalid-state", 1),
        ("lease-restore-accepts-duplicate-address", 1),
        ("lease-restore-accepts-duplicate-client", 1),
        ("lease-restore-drops-valid-on-duplicate", 1),
        ("lease-duplicate-checks-expired-records", 1),
        ("lease-offer-grants-held-address", 97),
        ("lease-request-accepts-held-address", 97),
        ("lease-renew-does-not-extend", 1_531),
        ("lease-bound-uses-offer-window", 1),
        ("lease-no-pool-check", 1),
        ("lease-quarantined-client-offered", 4_501),
    ];
    for (m, (name, early)) in ms.iter().zip(expected) {
        assert_eq!(m["mutant"], name);
        assert_eq!(m["status"], "passed", "{m}");
        assert_eq!(m["early_pairs"], early, "{m}");
        assert!(m["mismatches"].as_u64().unwrap() > 0, "{m}");
        assert!(!m["counterexamples"].as_array().unwrap().is_empty(), "{m}");
    }
}
