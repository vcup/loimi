//! Reconcile decision projection of network reconciliation. Enumerate
//! guard combinations, including unreachable ones, independently of global BFS.
//! Confirmation is per interface: there is no whole-batch rejection, so the
//! former state-level `irreversible` guard is retained only as an enumerated
//! dimension and no longer decides the outcome.
use serde_json::{Value, json};
type Text = &'static str;
#[derive(Clone, Copy, Debug)]
struct State {
    persisted: bool,
    resumed: bool,
    eligible_phase: bool,
    // Kept only to enumerate the historical 64 guard combinations. Per-interface
    // confirmation removed the whole-batch `irreversible` guard, so this
    // dimension no longer decides the outcome; all 64 states still project.
    #[allow(dead_code)]
    irreversible: bool,
    op1: bool,
    recorded: bool,
}
#[derive(Clone, Copy, Debug)]
struct Event {
    key: bool,
    initial: Text,
    write: Text,
    last: Text,
    peer: Text,
    confirm: bool,
}
const READ: [Text; 3] = ["consistent", "drift", "unobservable"];
const BOOL: [bool; 2] = [false, true];
fn events() -> Vec<Event> {
    let mut out = Vec::new();
    for key in BOOL {
        for initial in READ {
            for write in ["ok", "fail", "partial", "unknown", "ack_unknown"] {
                for last in READ {
                    for peer in ["clear", "irreversible", "unobservable"] {
                        for confirm in BOOL {
                            out.push(Event {
                                key,
                                initial,
                                write,
                                last,
                                peer,
                                confirm,
                            });
                        }
                    }
                }
            }
        }
    }
    out
}
// Project the transition to phase, diagnostic and ledger append.
type Decision = (Text, Text, bool);
fn oracle(s: State, e: Event) -> Decision {
    match (
        s.persisted,
        s.resumed,
        s.eligible_phase,
        e.key && s.op1,
        s.recorded,
    ) {
        (true, false, true, false, _) => {
            return ("rejected", "reconcile-key-mismatch", false);
        }
        (true, false, true, true, false) => (),
        _ => return ("unchanged", "", false),
    }
    match (e.peer, e.confirm, e.initial, e.write, e.last) {
        // An unconfirmed interface cannot be proven reversible: an
        // unobservable peer is unknown irreversibility, not a reversible one.
        ("unobservable", false, ..) => ("failed", "reconcile-irreversible-unconfirmed", true),
        ("unobservable", true, ..) => ("failed", "reconcile-observe-unknown", true),
        ("irreversible", false, ..) => ("failed", "reconcile-irreversible-unconfirmed", true),
        (_, _, "consistent", ..) => ("applied", "reconcile-no-write-needed", true),
        (_, _, "unobservable", ..) => ("unknown", "reconcile-unobservable", true),
        (_, _, _, "ok", "consistent") => ("applied", "reconcile-readback-consistent", true),
        (_, _, _, "ok", "drift") => ("needs_recovery", "reconcile-drift", true),
        (_, _, _, "ok", _) => ("unknown", "reconcile-final-unobservable", true),
        (_, _, _, "fail", _) => ("needs_recovery", "reconcile-write-failed", true),
        (_, _, _, "partial", _) => ("needs_recovery", "reconcile-partial", true),
        _ => ("unknown", "reconcile-write-ack-unknown", true),
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Clean,
    Convergence,
    Partial,
    Key,
    Confirm,
    Prescan,
}
use Fault::*;
fn step(s: State, mut e: Event, f: Fault) -> Decision {
    if f == Convergence {
        return ("needs_recovery", "reconcile-never-converges", false);
    }
    if !s.eligible_phase || s.resumed || !s.persisted {
        // The key-reuse mutant clears the ledger before the phase guard.
        if f == Key && s.persisted && s.recorded {
            return ("unchanged", "ledger-cleared", false);
        }
        return ("unchanged", "", false);
    }
    if f == Confirm {
        // The mutant ignores the interface's own confirmation and treats an
        // unconfirmed irreversible/unobservable interface as confirmed.
        e.confirm = true;
    }
    if f != Key {
        if !s.op1 || !e.key {
            return ("rejected", "reconcile-key-mismatch", false);
        }
        if s.recorded {
            return ("unchanged", "", false);
        }
    }
    let append = f != Partial;
    if e.peer == "unobservable" {
        return if e.confirm {
            ("failed", "reconcile-observe-unknown", append)
        } else {
            ("failed", "reconcile-irreversible-unconfirmed", append)
        };
    }
    if f != Prescan && !e.confirm && e.peer == "irreversible" {
        return ("failed", "reconcile-irreversible-unconfirmed", append);
    }
    if e.initial == "unobservable" {
        return ("unknown", "reconcile-unobservable", append);
    }
    if e.initial == "consistent" {
        return ("applied", "reconcile-no-write-needed", append);
    }
    match e.write {
        "partial" => ("needs_recovery", "reconcile-partial", append),
        "fail" => ("needs_recovery", "reconcile-write-failed", append),
        "unknown" | "ack_unknown" => ("unknown", "reconcile-write-ack-unknown", append),
        _ => match e.last {
            "unobservable" => ("unknown", "reconcile-final-unobservable", append),
            "consistent" => ("applied", "reconcile-readback-consistent", append),
            _ => ("needs_recovery", "reconcile-drift", append),
        },
    }
}
fn exercises(f: Fault, e: Event) -> bool {
    match f {
        Clean => true,
        Convergence => e.initial != "unobservable" && e.write == "ok" && e.last == "consistent",
        Partial => e.initial == "drift" && e.write == "partial",
        Key => !e.key && e.peer == "clear" && e.confirm,
        Confirm => {
            !e.confirm && e.initial == "drift" && e.write == "ok" && e.last == "consistent" && e.key
        }
        Prescan => e.peer == "irreversible" && !e.confirm,
    }
}
pub fn check() -> Result<Value, String> {
    let events = events();
    let mut audits = Vec::new();
    let mut pairs = 0;
    let mut failures = Vec::new();
    for (f, name) in [
        (Clean, "baseline"),
        (Convergence, "reconcile-no-convergence"),
        (Partial, "reconcile-partial-not-returned"),
        (Key, "reconcile-key-reused"),
        (Confirm, "reconcile-confirm-ignored"),
        (Prescan, "reconcile-prescan-vouches-for-peer"),
    ] {
        let mut checked = 0;
        let mut mismatches = 0;
        let mut first = None;
        for bits in 0..64 {
            let s = State {
                persisted: bits & 1 != 0,
                resumed: bits & 2 != 0,
                eligible_phase: bits & 4 != 0,
                irreversible: bits & 8 != 0,
                op1: bits & 16 != 0,
                recorded: bits & 32 != 0,
            };
            for &e in events.iter().filter(|&&e| exercises(f, e)) {
                checked += 1;
                let expected = oracle(s, e);
                let actual = step(s, e, f);
                if actual != expected {
                    mismatches += 1;
                    first.get_or_insert_with(||json!({"state":format!("{s:?}"),"event":format!("{e:?}"),"expected":expected,"actual":actual}));
                }
            }
        }
        if f == Clean {
            pairs = checked;
            if let Some(example) = first {
                failures.push(example);
            }
        } else {
            if mismatches == 0 {
                failures.push(json!({"surviving_mutant":name}));
            }
            audits.push(json!({"mutant":name,"pairs":checked,"mismatches":mismatches,"first_counterexample":first}));
        }
    }
    if pairs != 64 * 540 {
        return Err(format!("incomplete reconcile matrix: {pairs}"));
    }
    Ok(
        json!({"scope":"reconcile guard projection: phase, reason, ledger append; includes unreachable combinations","status":if failures.is_empty(){"passed"}else{"failed"},"coverage":{"projected_states":64,"event_payloads":events.len(),"state_event_pairs":pairs},"mutants":audits,"counterexamples":failures}),
    )
}
#[test]
fn network_matrix() {
    let report = check().unwrap();
    assert_eq!(report["status"], "passed", "{report}");
    assert_eq!(report["mutants"].as_array().unwrap().len(), 5);
    // All five mutants are still killed. Pair counts are unchanged; the
    // mismatch counts below were rebaselined after P1-8(d) replaced the
    // whole-batch `irreversible-confirmation-required` gate with per-interface
    // confirmation (unconfirmed + unobservable is a named failure, never a
    // reversible interface). The former gate short-circuited inputs before the
    // per-interface seam, so two mutants now diverge on more inputs, while the
    // confirm-ignored seam now hits the per-interface decision directly and
    // diverges on fewer.
    for (audit, (pairs, mismatches)) in report["mutants"].as_array().unwrap().iter().zip([
        (1536, 1536),
        (2304, 36),
        (2880, 900),
        (192, 4),
        (5760, 90),
    ]) {
        assert_eq!(audit["pairs"], pairs);
        assert_eq!(audit["mismatches"], mismatches);
    }
}
