//! Bounded DHCP request model. Only the reference transition feeds reachability.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
type Text = &'static str;
const DEPTH: usize = 3;
const OFFER: u8 = 2;
const LEASE: u8 = 3;
const QUARANTINE: u8 = 1;
const NONE: Text = "none";
const POOL: [Text; 2] = ["pool-1", "pool-2"];
const OUTSIDE: Text = "pool-3";
const CID: Text = "cid-1";
const FRAMES: [(bool, Text); 4] = [
    (false, "mac-a"),
    (true, "mac-a"),
    (true, "mac-b"),
    (false, "mac-b"),
];
const SERVERS: [Text; 3] = ["absent", "self", "other"];
const REQUESTED: [Text; 4] = ["", POOL[0], POOL[1], OUTSIDE];
const CIADDR: [Text; 3] = ["", POOL[0], POOL[1]];
const PATHS: [Text; 3] = ["selecting", "init_reboot", "renewing"];
const DETAILS: [Text; 4] = [
    "server_identifier_with_ciaddr",
    "option_50_with_ciaddr",
    "server_identifier_without_option_50",
    "no_address_at_all",
];
const NOTE: Text = "release_ignores_option_50";
fn present(s: Text) -> Option<Text> {
    (!s.is_empty()).then_some(s)
}
#[derive(Clone, Copy, Default)]
struct Frame {
    kind: Text,
    cid: bool,
    mac: Text,
    server: Text,
    requested: Text,
    ci: Text,
    broadcast: bool,
    address: Text,
    now: u8,
}
impl Frame {
    fn echo(self) -> Text {
        if self.cid { CID } else { NONE }
    }
    fn wire_ci(self) -> Text {
        present(self.ci).unwrap_or("0")
    }
    fn json(self) -> Value {
        let mut v = json!({"kind":self.kind,"cid":self.cid.then_some(CID),"mac":self.mac});
        match self.kind {
            "advance" => return json!({"kind":"advance","now":self.now}),
            "decline" => v["address"] = json!(self.address),
            "request" | "release" => {
                v["ciaddr"] = json!(present(self.ci));
                v["requested"] = json!(present(self.requested));
                if self.kind == "request" {
                    v["server"] = json!(self.server);
                    v["channel"] = json!(if self.broadcast {
                        "broadcast"
                    } else {
                        "unicast"
                    });
                }
            }
            _ => {}
        }
        v
    }
}
fn facts() -> impl Iterator<Item = Frame> {
    SERVERS.into_iter().flat_map(|server| {
        REQUESTED.into_iter().flat_map(move |requested| {
            CIADDR.into_iter().map(move |ci| Frame {
                kind: "request",
                server,
                requested,
                ci,
                ..Frame::default()
            })
        })
    })
}
fn events() -> Vec<Frame> {
    let mut all = Vec::new();
    for kind in ["discover", "request", "rebinding", "decline", "release"] {
        for (cid, mac) in FRAMES {
            let f = Frame {
                kind,
                cid,
                mac,
                ..Frame::default()
            };
            match kind {
                "discover" => all.push(f),
                "request" => all.extend(facts().map(|x| Frame { cid, mac, ..x })),
                "rebinding" => all.push(Frame {
                    kind: "request",
                    broadcast: true,
                    server: "absent",
                    ci: POOL[0],
                    ..f
                }),
                "decline" => {
                    for address in [POOL[0], POOL[1], OUTSIDE] {
                        all.push(Frame { address, ..f })
                    }
                }
                "release" => {
                    for ci in CIADDR {
                        for requested in ["", POOL[0]] {
                            all.push(Frame { ci, requested, ..f })
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    all.extend((0..=4).map(|now| Frame {
        kind: "advance",
        now,
        ..Frame::default()
    }));
    all
}

// Empty path means malformed; the second field then names the contradiction.
fn table(f: Frame) -> (Text, Text) {
    match (f.server, f.requested, f.ci) {
        ("other", _, _) => ("other_server", ""),
        ("self", "", _) => ("", DETAILS[2]),
        ("self", a, "") => ("selecting", a),
        ("self", _, _) => ("", DETAILS[0]),
        ("absent", "", "") => ("", DETAILS[3]),
        ("absent", "", a) => ("renewing", a),
        ("absent", a, "") => ("init_reboot", a),
        ("absent", _, _) => ("", DETAILS[1]),
        _ => unreachable!(),
    }
}
fn classify(f: Frame) -> (Text, Text) {
    if f.server == "other" {
        return ("other_server", "");
    }
    if f.server == "self" {
        if f.requested.is_empty() {
            return ("", "server_identifier_without_option_50");
        }
        if !f.ci.is_empty() {
            return ("", "server_identifier_with_ciaddr");
        }
        return ("selecting", f.requested);
    }
    if !f.requested.is_empty() {
        if !f.ci.is_empty() {
            return ("", "option_50_with_ciaddr");
        }
        return ("init_reboot", f.requested);
    }
    if !f.ci.is_empty() {
        return ("renewing", f.ci);
    }
    ("", "no_address_at_all")
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Record {
    state: Text,
    address: Text,
    until: u8,
    mac: Text,
}
const EMPTY: Record = Record {
    state: NONE,
    address: "",
    until: 0,
    mac: "",
};
impl Record {
    fn live(self, now: u8) -> bool {
        self.state != NONE && self.until > now
    }
    fn matches(self, a: Text) -> bool {
        self.state != NONE && self.address == a
    }
    fn json(self) -> Value {
        json!([self.state, self.address, self.until, self.mac])
    }
}
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct State {
    now: u8,
    book: [Record; 2],
    identity: Text,
    event: Text,
    reply: Text,
    counter: Text,
    detail: Text,
    note: Text,
    echo: Text,
    ci: Text,
    path: Text,
}
impl State {
    fn idle(now: u8, book: [Record; 2]) -> Self {
        Self {
            now,
            book,
            identity: NONE,
            event: NONE,
            reply: NONE,
            counter: NONE,
            detail: NONE,
            note: NONE,
            echo: NONE,
            ci: "0",
            path: NONE,
        }
    }
    fn initial() -> Self {
        Self::idle(
            0,
            [
                Record {
                    state: "bound",
                    address: POOL[0],
                    until: 4,
                    mac: "mac-a",
                },
                EMPTY,
            ],
        )
    }
    fn frame(self, id: usize) -> Self {
        Self {
            identity: ["hw", "cid"][id],
            ..Self::idle(self.now, self.book)
        }
    }
    fn conflict(self, id: usize, a: Text) -> Option<Text> {
        let peer = self.book[1 - id];
        (peer.live(self.now) && peer.address == a).then_some(if peer.state == "quarantined" {
            "address_quarantined"
        } else {
            "address_in_use"
        })
    }
    fn json(self) -> Value {
        json!({
            "now": self.now,
            "hw": self.book[0].json(),
            "cid": self.book[1].json(),
            "last_identity": self.identity,
            "last_event": self.event,
            "last_reply": self.reply,
            "last_counter": self.counter,
            "last_detail": self.detail,
            "last_note": self.note,
            "last_echo": self.echo,
            "last_ciaddr": self.ci,
            "last_path": self.path
        })
    }
}

fn oracle(s: State, f: Frame) -> State {
    let id = f.cid as usize;
    let r = s.book[id];
    let live = r.live(s.now);
    let mut out = s.frame(id);
    match f.kind {
        "advance" if f.now > s.now => State::idle(f.now, s.book),
        "advance" => s,
        "discover" if live && r.state == "quarantined" => State {
            event: "quarantined",
            counter: "quarantined",
            detail: "client_quarantined",
            ..out
        },
        "discover" => {
            let until = s.now + OFFER;
            out.book[id] = if live {
                Record {
                    until: r.until.max(until),
                    mac: f.mac,
                    ..r
                }
            } else {
                let address = POOL
                    .into_iter()
                    .find(|&a| s.conflict(id, a).is_none())
                    .unwrap();
                Record {
                    state: "offered",
                    address,
                    until,
                    mac: f.mac,
                }
            };
            State {
                event: "offer",
                reply: "offer",
                counter: "offers",
                echo: f.echo(),
                ..out
            }
        }
        "decline" if r.matches(f.address) => {
            out.book[id] = Record {
                state: "quarantined",
                until: s.now + QUARANTINE,
                ..r
            };
            State {
                event: "declined",
                ..out
            }
        }
        "decline" => State {
            event: "declined_unknown_lease",
            detail: "no_matching_lease",
            ..out
        },
        "release" if f.ci.is_empty() => State {
            event: "malformed",
            counter: "malformed",
            detail: "release_without_ciaddr",
            ..out
        },
        "release" => {
            if !f.requested.is_empty() {
                out.note = NOTE
            }
            if r.matches(f.ci) {
                out.book[id] = EMPTY;
                State {
                    event: "released",
                    ..out
                }
            } else {
                State {
                    event: "released_unknown_lease",
                    detail: "no_matching_lease",
                    ..out
                }
            }
        }
        "request" => {
            let (path, a) = table(f);
            let echo = f.echo();
            let nak = |detail| State {
                event: "nak",
                reply: "nak",
                counter: "naks",
                detail,
                echo,
                path,
                ..out
            };
            // RFC 2131: address failures take priority over path-specific duties.
            match (path, s.conflict(id, a)) {
                ("other_server", _) => State {
                    event: "other_server",
                    counter: "other_server",
                    ..out
                },
                ("", _) => State {
                    event: "malformed",
                    counter: "malformed",
                    detail: a,
                    ..out
                },
                _ if !POOL.contains(&a) => nak("address_not_in_pool"),
                (_, Some(reason)) => nak(reason),
                _ if live && r.state == "quarantined" => nak("client_quarantined"),
                _ if !live && path != "selecting" => State {
                    event: "silent",
                    counter: "silent",
                    detail: if path == "init_reboot" {
                        "init_reboot_unknown"
                    } else {
                        "renew_unknown"
                    },
                    path,
                    ..out
                },
                _ if path != "selecting" && r.address != a => nak("address_mismatch"),
                _ => {
                    out.book[id] = Record {
                        state: "bound",
                        address: a,
                        until: s.now + LEASE,
                        mac: f.mac,
                    };
                    State {
                        event: "ack",
                        reply: "ack",
                        counter: "acks",
                        echo,
                        ci: f.wire_ci(),
                        path,
                        ..out
                    }
                }
            }
        }
        _ => unreachable!(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mutation {
    Clean,
    AlwaysHw,
    AlwaysCid,
    NoEcho,
    ExtraEcho,
    Require50,
    NoRebind,
    AnswerMalformed,
    AnswerOther,
    InitAck,
    InitNak,
    RenewCommit,
    RenewNak,
    SilentNak,
    SilentError,
    SkipConflict,
    ForeignAck,
    OutsideAck,
    NoExtend,
    ZeroCi,
    Release50,
}
use Mutation::*;
const MUTANTS: &[(Mutation, Text)] = &[
    (AlwaysHw, "request-identity-always-chaddr"),
    (AlwaysCid, "request-identity-always-client-id"),
    (NoEcho, "request-client-id-never-echoed"),
    (ExtraEcho, "request-client-id-echoed-when-absent"),
    (Require50, "request-renew-needs-option-50"),
    (NoRebind, "request-rebinding-not-served"),
    (AnswerMalformed, "request-malformed-shape-answered"),
    (AnswerOther, "request-other-server-answered"),
    (InitAck, "request-init-reboot-unknown-acks"),
    (InitNak, "request-init-reboot-unknown-naks"),
    (RenewCommit, "request-renew-unknown-commits"),
    (RenewNak, "request-renew-unknown-naks"),
    (SilentNak, "request-silent-counted-as-nak"),
    (SilentError, "request-silent-treated-as-lease-error"),
    (SkipConflict, "request-address-reasons-yield-to-path"),
    (ForeignAck, "request-renewal-naming-a-foreign-address-acks"),
    (OutsideAck, "request-unleaseable-address-accepted"),
    (NoExtend, "request-renew-does-not-extend"),
    (ZeroCi, "request-ack-carries-zero-ciaddr"),
    (Release50, "request-release-option-50-wins"),
];
fn exercises(m: Mutation, f: Frame) -> bool {
    match m {
        AlwaysHw | NoEcho => f.cid,
        AlwaysCid | ExtraEcho => f.kind != "advance" && !f.cid,
        Release50 => f.kind == "release" && !f.requested.is_empty(),
        _ if f.kind != "request" => false,
        _ => {
            let path = table(f).0;
            match m {
                Require50 | SkipConflict | RenewCommit | RenewNak => path == "renewing",
                NoRebind => path == "renewing" && f.broadcast,
                AnswerMalformed => path.is_empty(),
                AnswerOther => f.server == "other",
                InitAck | InitNak => path == "init_reboot",
                SilentNak | SilentError | ForeignAck | NoExtend => {
                    matches!(path, "init_reboot" | "renewing")
                }
                ZeroCi => !f.ci.is_empty(),
                OutsideAck => f.requested == OUTSIDE,
                _ => false,
            }
        }
    }
}

fn step(s: State, f: Frame, m: Mutation) -> State {
    if f.kind == "advance" {
        if f.now <= s.now {
            return s;
        }
        return State::idle(f.now, s.book);
    }
    let id = match m {
        AlwaysHw => 0,
        AlwaysCid => 1,
        _ => f.cid as usize,
    };
    let echo = match m {
        NoEcho => NONE,
        ExtraEcho => CID,
        _ => f.echo(),
    };
    let r = s.book[id];
    let live = r.live(s.now);
    let mut out = s.frame(id);
    if f.kind == "discover" {
        if live && r.state == "quarantined" {
            out.event = "quarantined";
            out.counter = "quarantined";
            out.detail = "client_quarantined";
            return out;
        }
        let slot = &mut out.book[id];
        if live {
            slot.until = slot.until.max(s.now + OFFER)
        } else {
            let address = if s.conflict(id, POOL[0]).is_some() {
                POOL[1]
            } else {
                POOL[0]
            };
            *slot = Record {
                state: "offered",
                address,
                until: s.now + OFFER,
                mac: f.mac,
            }
        }
        slot.mac = f.mac;
        out.event = "offer";
        out.reply = "offer";
        out.counter = "offers";
        out.echo = echo;
        return out;
    }
    if f.kind == "decline" {
        if !r.matches(f.address) {
            out.event = "declined_unknown_lease";
            out.detail = "no_matching_lease"
        } else {
            out.event = "declined";
            out.book[id].state = "quarantined";
            out.book[id].until = s.now + QUARANTINE
        }
        return out;
    }
    if f.kind == "release" {
        let use_option = m == Release50 && !f.requested.is_empty();
        let a = if use_option { f.requested } else { f.ci };
        if a.is_empty() {
            return State {
                event: "malformed",
                counter: "malformed",
                detail: "release_without_ciaddr",
                ..out
            };
        }
        if !use_option && !f.requested.is_empty() {
            out.note = NOTE
        }
        if !r.matches(a) {
            out.event = "released_unknown_lease";
            out.detail = "no_matching_lease"
        } else {
            out.book[id] = EMPTY;
            out.event = "released"
        }
        return out;
    }
    let (mut path, mut address) = classify(f);
    if path == "other_server" && m != AnswerOther {
        return State {
            event: "other_server",
            counter: "other_server",
            ..out
        };
    }
    if path == "renewing" && (m == Require50 || m == NoRebind && f.broadcast) {
        return State {
            event: "malformed",
            counter: "malformed",
            detail: "no_address_at_all",
            ..out
        };
    }
    if path.is_empty() && m != AnswerMalformed {
        return State {
            event: "malformed",
            counter: "malformed",
            detail: address,
            ..out
        };
    }
    if path.is_empty() || path == "other_server" {
        path = "selecting";
        address = present(f.requested).unwrap_or(f.ci)
    }
    out.path = path;
    let refuse = |detail| State {
        event: "nak",
        reply: "nak",
        counter: "naks",
        echo,
        detail,
        ..out
    };
    if !POOL.contains(&address) {
        if m != OutsideAck {
            return refuse("address_not_in_pool");
        }
    } else {
        if !(m == SkipConflict && path == "renewing")
            && let Some(reason) = s.conflict(id, address)
        {
            return refuse(reason);
        }
        if live && r.state == "quarantined" {
            return refuse("client_quarantined");
        }
        if !live && path != "selecting" {
            let init = path == "init_reboot";
            match (m, init) {
                (InitAck, true) | (RenewCommit, false) => {}
                (InitNak, true) | (RenewNak, false) => return refuse("address_mismatch"),
                _ => {
                    out.event = "silent";
                    out.counter = match m {
                        SilentNak => "naks",
                        SilentError => "lease_errors",
                        _ => "silent",
                    };
                    out.detail = if m == SilentError {
                        "no_matching_lease"
                    } else if init {
                        "init_reboot_unknown"
                    } else {
                        "renew_unknown"
                    };
                    return out;
                }
            }
        }
        if live && path != "selecting" && r.address != address && m != ForeignAck {
            return refuse("address_mismatch");
        }
    }
    let until = if m == NoExtend && live {
        r.until
    } else {
        s.now + LEASE
    };
    out.book[id] = Record {
        state: "bound",
        address,
        until,
        mac: f.mac,
    };
    out.event = "ack";
    out.reply = "ack";
    out.counter = "acks";
    out.echo = echo;
    if m != ZeroCi {
        out.ci = f.wire_ci()
    }
    out
}

const VOCABULARY: Text = "request_vocabulary_is_closed";
const RECORDS: Text = "records_keep_declared_states";
const NO_STEAL: Text = "a_commit_never_takes_an_address_the_other_record_holds_live";
const IDENTITY: Text = "identifier_source_is_the_identity";
const REUSE: Text = "a_chaddr_change_under_a_client_identifier_reuses_the_record";
const ECHO: Text = "option_61_is_echoed_exactly_when_the_client_sent_one";
const ISOLATION: Text = "the_silent_counter_is_isolated";
const EXTEND: Text = "a_renewing_request_with_a_record_is_acknowledged_and_extended";
const RENEW_VALID: Text = "renewing_is_never_a_malformed_frame";
const REBIND: Text = "rebinding_is_served_like_renewing";
const INIT_SILENT: Text = "an_unknown_init_reboot_is_silent";
const RENEW_SILENT: Text = "an_unknown_renewal_is_silent_not_a_nak";
const NO_COMMIT: Text = "silence_commits_no_lease";
const MALFORMED: Text = "a_malformed_shape_is_dropped_without_a_reply";
const OTHER_SERVER: Text = "a_request_naming_another_server_is_not_answered";
const ADDRESS_FIRST: Text = "address_reasons_outrank_the_request_path";
const MISMATCH: Text = "a_renewal_naming_a_foreign_address_is_a_nak";
const OUTSIDE_RULE: Text = "an_unleaseable_address_is_refused_with_a_nak";
const CIADDR_RULE: Text = "ack_carries_the_client_ciaddr_and_a_nak_does_not";
const QUARANTINED: Text = "a_quarantined_client_is_naked";
const RELEASE: Text = "release_identifies_the_lease_by_ciaddr_not_option_50";
const DECLINE: Text = "decline_quarantines_only_a_matching_lease";
const NO_SHORTENING: Text = "an_offer_never_shortens_a_reservation";
const RULES: &[Text] = &[
    VOCABULARY,
    RECORDS,
    NO_STEAL,
    IDENTITY,
    REUSE,
    ECHO,
    ISOLATION,
    EXTEND,
    RENEW_VALID,
    REBIND,
    INIT_SILENT,
    RENEW_SILENT,
    NO_COMMIT,
    MALFORMED,
    OTHER_SERVER,
    ADDRESS_FIRST,
    MISMATCH,
    OUTSIDE_RULE,
    CIADDR_RULE,
    QUARANTINED,
    RELEASE,
    DECLINE,
    NO_SHORTENING,
    "differential_disabled",
];
fn invariants(s: State, f: Frame, t: State, mut fail: impl FnMut(Text)) {
    let id = f.cid as usize;
    let r = s.book[id];
    let grant = t.book[id];
    let peer = t.book[1 - id];
    let live = r.live(s.now);
    if !matches!(
        t.event,
        NONE | "offer"
            | "ack"
            | "nak"
            | "silent"
            | "malformed"
            | "other_server"
            | "lease_error"
            | "quarantined"
            | "declined"
            | "declined_unknown_lease"
            | "released"
            | "released_unknown_lease"
    ) || !matches!(t.reply, NONE | "offer" | "ack" | "nak")
        || !matches!(
            t.counter,
            NONE | "offers"
                | "acks"
                | "naks"
                | "silent"
                | "other_server"
                | "malformed"
                | "lease_errors"
                | "quarantined"
        )
        || !(DETAILS.contains(&t.detail)
            || matches!(
                t.detail,
                NONE | "address_not_in_pool"
                    | "address_in_use"
                    | "address_quarantined"
                    | "client_quarantined"
                    | "address_mismatch"
                    | "init_reboot_unknown"
                    | "renew_unknown"
                    | "no_matching_lease"
                    | "release_without_ciaddr"
            ))
        || !matches!(t.note, NONE | NOTE)
        || !(t.path == NONE || PATHS.contains(&t.path))
        || !matches!(t.identity, NONE | "hw" | "cid")
        || !matches!(
            f.kind,
            "discover" | "request" | "decline" | "release" | "advance"
        )
    {
        fail(VOCABULARY)
    }
    for slot in t.book {
        if !matches!(slot.state, NONE | "offered" | "bound" | "quarantined")
            || slot.state == NONE && !slot.address.is_empty()
        {
            fail(RECORDS)
        }
    }
    if matches!(f.kind, "discover" | "request")
        && matches!(t.reply, "offer" | "ack")
        && !(live && r.address == grant.address)
        && grant.live(t.now)
        && peer.live(t.now)
        && peer.address == grant.address
    {
        fail(NO_STEAL)
    }
    if f.kind != "advance" {
        if peer != s.book[1 - id] {
            fail(IDENTITY)
        }
        if t.identity != ["hw", "cid"][id] {
            fail(IDENTITY)
        }
        if t.echo != if t.reply != NONE { f.echo() } else { NONE } {
            fail(ECHO)
        }
    }
    let offer = f.kind == "discover" && t.event == "offer" && live;
    if offer && f.cid && f.mac != r.mac && grant.address != r.address {
        fail(REUSE)
    }
    if (t.event == "silent") != (t.counter == "silent") {
        fail(ISOLATION)
    }
    if t.event == "silent" && t.book != s.book {
        fail(NO_COMMIT)
    }
    if offer && grant.until < r.until.max(s.now + OFFER) {
        fail(NO_SHORTENING)
    }
    match f.kind {
        "request" => {
            let (path, a) = table(f);
            if path.is_empty() {
                if (t.event, t.reply, t.counter) != ("malformed", NONE, "malformed") {
                    fail(MALFORMED)
                }
                if grant != r {
                    fail(MALFORMED)
                }
            }
            if f.server == "other"
                && (t.event, t.reply, t.counter) != ("other_server", NONE, "other_server")
            {
                fail(OTHER_SERVER)
            }
            if path == "renewing" {
                if t.event == "malformed" {
                    fail(RENEW_VALID)
                }
                if f.broadcast && t.path != "renewing" {
                    fail(REBIND)
                }
            }
            let nak = |why| t.event == "nak" && t.detail == why;
            if PATHS.contains(&path) {
                if !POOL.contains(&a) {
                    if !nak("address_not_in_pool") {
                        fail(OUTSIDE_RULE)
                    }
                } else if let Some(why) = s.conflict(id, a) {
                    if !nak(why) {
                        fail(ADDRESS_FIRST)
                    }
                } else if live && r.state == "quarantined" {
                    if !nak("client_quarantined") {
                        fail(QUARANTINED)
                    }
                } else if path != "selecting" {
                    if !live {
                        let (reason, name) = if path == "init_reboot" {
                            ("init_reboot_unknown", INIT_SILENT)
                        } else {
                            ("renew_unknown", RENEW_SILENT)
                        };
                        if (t.event, t.reply, t.detail) != ("silent", NONE, reason) {
                            fail(name)
                        }
                    } else if r.address != a {
                        if !nak("address_mismatch") {
                            fail(MISMATCH)
                        }
                    } else if t.event != "ack"
                        || grant.state != "bound"
                        || grant.address != a
                        || grant.until != t.now + LEASE
                    {
                        fail(EXTEND)
                    }
                }
            }
            if t.reply == "ack" && t.ci != f.wire_ci() || t.reply == "nak" && t.ci != "0" {
                fail(CIADDR_RULE)
            }
        }
        "release" => {
            if f.ci.is_empty() {
                if t.event != "malformed" || t.detail != "release_without_ciaddr" {
                    fail(RELEASE)
                }
            } else {
                if t.note != if f.requested.is_empty() { NONE } else { NOTE } {
                    fail(RELEASE)
                }
                if r.matches(f.ci) {
                    if t.event != "released" || grant.state != NONE {
                        fail(RELEASE)
                    }
                } else if t.event != "released_unknown_lease" {
                    fail(RELEASE)
                }
            }
        }
        "decline" => {
            if r.matches(f.address) {
                if t.event != "declined"
                    || grant.state != "quarantined"
                    || grant.address != f.address
                {
                    fail(DECLINE)
                }
            } else if t.event != "declined_unknown_lease" || grant != r {
                fail(DECLINE)
            }
        }
        _ => {}
    }
}

fn status(ok: bool) -> Text {
    if ok { "passed" } else { "failed" }
}
fn classification() -> Value {
    const NAMES: [Text; 9] = [
        "classification_matches_its_independent_executor",
        "selecting_names_the_requested_address",
        "init_reboot_names_the_requested_address",
        "renewing_names_the_ciaddr_and_never_needs_option_50",
        "a_ciaddr_with_option_50_is_never_served",
        "a_named_ciaddr_is_never_selecting",
        "a_server_identifier_without_option_50_is_never_served",
        "a_request_with_no_address_at_all_is_never_served",
        "every_declared_classification_outcome_is_reachable",
    ];
    let mut produced = BTreeMap::new();
    let mut errors = Vec::new();
    let mut mismatches = 0;
    let mut rows = 0;
    for f in facts() {
        rows += 1;
        let (path, a) = table(f);
        let actual = classify(f);
        *produced
            .entry(if path.is_empty() { a } else { path })
            .or_insert(0) += 1;
        let served = PATHS.contains(&path);
        let ci = !f.ci.is_empty();
        let req = !f.requested.is_empty();
        let named = f.server == "self";
        let checks = [
            (path, a) == actual,
            path != "selecting" || a == f.requested,
            path != "init_reboot" || a == f.requested,
            path != "renewing" || a == f.ci,
            !(req && ci && served),
            !(named && ci && path == "selecting"),
            !(named && !req && served),
            f.server != "absent" || req || ci || path.is_empty(),
        ];
        for (i, ok) in checks.into_iter().enumerate() {
            if ok {
                continue;
            }
            let mut e =
                json!({"invariant":NAMES[i],"facts":[f.server,present(f.requested),present(f.ci)]});
            match i {
                0 => {
                    mismatches += 1;
                    e["expected"] = json!([present(path), present(a)]);
                    e["actual"] = json!([present(actual.0), present(actual.1)])
                }
                1..=3 => e["address"] = json!(a),
                5 => {}
                _ => e["path"] = json!(path),
            }
            errors.push(e)
        }
    }
    let missing: BTreeSet<_> = DETAILS
        .into_iter()
        .chain(PATHS)
        .chain(["other_server"])
        .filter(|x| !produced.contains_key(x))
        .collect();
    if !missing.is_empty() {
        errors.push(json!({"invariant":NAMES[8],"missing":missing}))
    }
    let rules: BTreeMap<_, _> = NAMES
        .into_iter()
        .map(|name| (name, !errors.iter().any(|e| e["invariant"] == name)))
        .collect();
    json!({
        "status": status(errors.is_empty()),
        "coverage": {"facts": rows,
        "server_facts": SERVERS,
        "requested_facts": REQUESTED.map(present),
        "ciaddr_facts": CIADDR.map(present),
        "produced": produced,
        "differential": {"enabled": true,
        "rows": rows,
        "mismatches": mismatches}},
        "invariants": rules,
        "counterexamples": errors
    })
}

type Node = (State, Vec<Frame>);
fn reachable(events: &[Frame]) -> Vec<Node> {
    let first = State::initial();
    let mut seen = HashSet::from([first]);
    let mut nodes = vec![(first, vec![])];
    let mut start = 0;
    for _ in 0..DEPTH {
        let end = nodes.len();
        for i in start..end {
            for &f in events {
                let t = oracle(nodes[i].0, f);
                if seen.insert(t) {
                    let mut trace = nodes[i].1.clone();
                    trace.push(f);
                    nodes.push((t, trace))
                }
            }
        }
        start = end
    }
    nodes
}

#[derive(Default)]
struct Matrix {
    pairs: usize,
    mismatches: usize,
    counts: BTreeMap<Text, usize>,
    errors: Vec<Value>,
    violated: BTreeSet<Text>,
}
impl Matrix {
    fn visit(&mut self, (s, trace): &Node, f: Frame, m: Mutation) {
        self.pairs += 1;
        *self.counts.entry(f.kind).or_default() += 1;
        let expected = oracle(*s, f);
        let actual = step(*s, f, m);
        let mut fail = |name: Text| {
            self.violated.insert(name);
            if self.errors.len() < 40 {
                let trace: Vec<_> = trace.iter().map(|item| item.json()).collect();
                self.errors.push(json!({"invariant":name,"trace":trace,"event":f.json(),"expected":expected.json(),"actual":actual.json()}))
            }
        };
        if actual != expected {
            self.mismatches += 1;
            fail("model_matches_independent_oracle")
        }
        invariants(*s, f, actual, fail)
    }
}

fn mutant(nodes: &[Node], events: &[Frame], m: Mutation, name: Text) -> Value {
    let seam: Vec<_> = events
        .iter()
        .copied()
        .filter(|&f| exercises(m, f))
        .collect();
    let kinds: BTreeSet<_> = seam.iter().map(|f| f.kind).collect();
    let walk = |early_stop| {
        let mut result = Matrix::default();
        for node in nodes {
            for &f in &seam {
                result.visit(node, f, m);
                if early_stop && !result.errors.is_empty() && result.counts.len() == kinds.len() {
                    return result;
                }
            }
        }
        result
    };
    let quick = walk(true);
    let mut result = walk(false);
    assert_eq!(result.pairs, nodes.len() * seam.len());
    assert_eq!(
        quick.counts.keys().collect::<BTreeSet<_>>(),
        result.counts.keys().collect()
    );
    crate::same_mutant_verdict(
        name,
        quick.mismatches,
        &quick.errors,
        result.mismatches,
        &result.errors,
    );
    result.errors.truncate(2);
    json!({
        "mutant": name,
        "status": status(result.mismatches>0),
        "models": [{"model": "dhcp_request",
        "status": status(!result.errors.is_empty()),
        "mismatches": result.mismatches,
        "pairs": result.pairs,
        "declared_pairs": nodes.len()*seam.len(),
        "reachable_states": nodes.len(),
        "event_payloads": seam.len(),
        "event_checks": result.counts,
        "seam_kinds": kinds,
        "seam_kinds_exercised": result.counts.len()==kinds.len(),
        "counterexamples": result.errors}]
    })
}

pub fn check() -> Result<Value, String> {
    let events = events();
    let nodes = reachable(&events);
    let mut result = Matrix::default();
    for node in &nodes {
        for &f in &events {
            result.visit(node, f, Clean)
        }
    }
    let rules: BTreeMap<_, _> = RULES
        .iter()
        .map(|&name| (name, !result.violated.contains(name)))
        .collect();
    let mutants: Vec<_> = MUTANTS
        .iter()
        .map(|&(m, name)| mutant(&nodes, &events, m, name))
        .collect();
    let classification = classification();
    let passed = result.errors.is_empty()
        && classification["status"] == "passed"
        && mutants
            .iter()
            .all(|m| m["status"] == "passed" && m["models"][0]["seam_kinds_exercised"] == true);
    Ok(json!({"status":status(passed),"coverage":{
"reachable_states":nodes.len(),"event_payloads":events.len(),"state_event_pairs":result.pairs,"declared_state_event_pairs":nodes.len()*events.len(),
"event_checks":result.counts,"max_depth":DEPTH,"counterexamples_retained":result.errors.len(),
"matrix":{"walked":true,"reason":"every reachable pair visited"},
"differential":{"enabled":true,"pairs":result.pairs,"mismatches":result.mismatches,"mutants":[]}},
"invariants":rules,"counterexamples":result.errors,"classification":classification,"mutants":mutants}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_request_matrix() {
        let v = check().unwrap();
        assert_eq!(v["status"], "passed");
        assert_eq!(v["coverage"]["reachable_states"], 5283);
        assert_eq!(v["coverage"]["event_payloads"], 193);
        assert_eq!(v["coverage"]["state_event_pairs"], 1019619);
        assert_eq!(v["classification"]["coverage"]["facts"], 36);
        let mutants = v["mutants"].as_array().unwrap();
        assert_eq!(mutants.len(), 20);
        for m in mutants {
            let model = &m["models"][0];
            assert_eq!(model["seam_kinds_exercised"], true);
            assert_eq!(
                model["counterexamples"][0]["invariant"],
                "model_matches_independent_oracle"
            );
        }
    }
    #[test]
    fn expiry_only_affects_live_lookups() {
        let s = State::idle(4, State::initial().book);
        let f = Frame {
            kind: "request",
            server: "absent",
            ci: POOL[0],
            mac: "mac-a",
            ..Frame::default()
        };
        for (kind, event) in [
            ("request", "silent"),
            ("decline", "declined"),
            ("release", "released"),
        ] {
            let frame = Frame {
                kind,
                address: POOL[0],
                ..f
            };
            assert_eq!(oracle(s, frame).event, event);
            assert_eq!(step(s, frame, Clean).event, event)
        }
    }
}
