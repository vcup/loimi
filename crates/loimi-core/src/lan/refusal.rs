//! What a record refusal *is* on the management surface: one table, one truth.
//!
//! The forwarding and reverse-path records are unprovable (or a live foreign owner)
//! for five named reasons that all mean "a file exists and this gateway may not act
//! on it" — two cross-namespace words, two no-namespace words, and the pre-global
//! baseline file. Until this module each of them reached the HTTP envelope through the
//! generic fallback, so the operator saw `500` ("this gateway is broken") for a state
//! that is neither broken nor unknown: the record is readable, nothing was written,
//! and the repair is a named action on a named file.
//!
//! The three facts the surface needs are therefore declared **here**, beside the
//! constants that produce the kinds, rather than spelled again in the API layer:
//!
//! * [`RefusalFacts::http_status`] — the classification, no longer inferred from the
//!   stage's fallback;
//! * [`RefusalFacts::operator_action`] — the one action that ends the refusal, so a
//!   script does not have to parse prose to decide what to do next;
//! * [`RefusalFacts::operator_action_note`] — why that action and not another,
//!   including why *retrying* is not one.
//!
//! Every word here is a **record refusal** with **zero writes**: it reaches the
//! operator when the record is the reason a request could not proceed, and the
//! repair is a named action on a named file (P0-5). The record itself is
//! *unprovable* — another namespace incarnation, an earlier build's name, a file
//! with no incarnation, the pre-global file — and the lifecycle treats it that way:
//! it is never adopted, restored, rewritten or deleted, and a plain `start` is not
//! refused by it: the start proceeds with its own observed pre-state and reports
//! `restore_pending` with the record's path and this table's message. A **live
//! foreign owner** (another slice in this namespace) is the one record collision
//! that still refuses the start.
//!
//! So the classification answers a caller that meets one of these words on an error
//! or in a status report: retrying the same verb without repairing the file gets
//! the same word, which is why these are `409` rather than the `503`-for-unknown
//! and `500`-for-broken neighbours. It is not a promise that `start` itself is
//! refused.
//!
//! The action words are deliberately **not** `restart_process`. That action exists for
//! an uncancellable lifecycle worker (see the API's `LAN_OPERATOR_ACTION`) and would
//! be actively wrong advice here: restarting the process leaves the stale file exactly
//! where it is.

use crate::lan::{forwarding, source_validation};

/// The action that ends a cross-namespace refusal: point the record path at this
/// incarnation's own record.
pub const REPAIR_STATE_PATH: &str = "repair_state_path";
/// The action that ends a no-namespace refusal: delete the record that names none.
pub const DELETE_STALE_RECORD: &str = "delete_stale_record";
/// The action that ends the pre-global refusal: delete the old baseline file.
pub const DELETE_LEGACY_BASELINE: &str = "delete_legacy_baseline";

/// One refusal as the management surface must present it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusalFacts {
    /// The error `kind` this row describes.
    pub kind: &'static str,
    /// The HTTP status this refusal answers with.
    pub http_status: u16,
    /// The single action left to an operator.
    pub operator_action: &'static str,
    /// Why that action, and why not a retry.
    pub operator_action_note: &'static str,
}

/// Every record refusal the management surface classifies. Five rows, no others: a
/// kind that is not here falls back to its stage, which is the existing behaviour for
/// the remaining record failures (`forwarding_state`, `forwarding_write`,
/// `forwarding_readback`, `source_validation_state`, …).
pub const RECORD_REFUSALS: &[RefusalFacts] = &[
    RefusalFacts {
        kind: forwarding::FOREIGN_NAMESPACE,
        // `409`: a readable record is in the way. Nothing about this request is
        // unknown and nothing on the host is broken -- the file belongs to another
        // namespace incarnation, which is a conflicting state of the resource.
        http_status: 409,
        operator_action: REPAIR_STATE_PATH,
        operator_action_note: "the record names another network namespace incarnation, so \
                               this gateway owns no forwarding here and wrote no sysctl; \
                               restarting or retrying changes nothing while the path still \
                               names that file. Point lan.forwarding_state_path at this \
                               incarnation's own record (the default is per-incarnation) or, \
                               once you have confirmed nobody owns it, delete the stale file \
                               and start again",
    },
    RefusalFacts {
        kind: source_validation::FOREIGN_NAMESPACE,
        http_status: 409,
        operator_action: REPAIR_STATE_PATH,
        operator_action_note: "the reverse-path record names another network namespace \
                               incarnation, so its per-interface rp_filter baselines belong \
                               to interfaces this gateway never observed and it wrote no \
                               sysctl; retrying changes nothing while the path still names \
                               that file. Point the record at this incarnation's own path \
                               (derived from lan.forwarding_state_path, default \
                               per-incarnation) or, once you have confirmed nobody owns it, \
                               delete the stale file and start again",
    },
    RefusalFacts {
        kind: forwarding::MISSING_NAMESPACE,
        // `409` for the same reason as above, one level down: the file is readable,
        // it just cannot be placed in any namespace incarnation.
        http_status: 409,
        operator_action: DELETE_STALE_RECORD,
        operator_action_note: "the record exists and parses but carries no network \
                               namespace incarnation (netns_id/boot_id/netns_cookie), so no \
                               namespace can prove it is its own -- including the one it sits \
                               in. This gateway wrote nothing and will refuse again on every \
                               retry: read the file (it is the only evidence of the pre-state \
                               a previous build observed), delete it, make sure \
                               net.ipv4.ip_forward holds the value this namespace should return \
                               to, then start again -- the next start records what it observes",
    },
    RefusalFacts {
        kind: source_validation::UNKNOWN_STATE,
        http_status: 409,
        operator_action: DELETE_STALE_RECORD,
        operator_action_note: "the record exists and parses but carries no network \
                               namespace incarnation, so its per-interface rp_filter baselines \
                               belong to no namespace this gateway can prove it is in. It \
                               wrote nothing and will refuse again on every retry: read the \
                               file (the baselines in it are the only evidence of what \
                               rp_filter was), delete it, restore conf.<interface>.rp_filter to \
                               the values this namespace should hold, then start again",
    },
    RefusalFacts {
        kind: forwarding::LEGACY_BASELINE,
        http_status: 409,
        operator_action: DELETE_LEGACY_BASELINE,
        operator_action_note: "the file is a pre-global per-slice baseline from a form this \
                               build no longer writes, and it names neither the slice nor the \
                               namespace incarnation that observed it, so it cannot be \
                               migrated: adopting it would restore a value another slice or \
                               another namespace observed. Read it first (its value is the only \
                               evidence of that pre-state), stop anything that could still own \
                               it, delete it, correct the sysctl if the value it carried is not \
                               what this namespace should return to, then start again",
    },
];

/// The classification for `kind`, or `None` when this kind is not a record refusal.
pub fn refusal_facts(kind: &str) -> Option<&'static RefusalFacts> {
    RECORD_REFUSALS.iter().find(|row| row.kind == kind)
}

/// The four namespace words, in the order the records raise them. Exported so a
/// surface (API, CLI, WebUI) can assert it explains **every** one of them.
pub const NAMESPACE_KINDS: [&str; 4] = [
    forwarding::FOREIGN_NAMESPACE,
    forwarding::MISSING_NAMESPACE,
    source_validation::FOREIGN_NAMESPACE,
    source_validation::UNKNOWN_STATE,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_namespace_word_is_classified_and_the_table_has_no_duplicates() {
        for kind in NAMESPACE_KINDS {
            let facts = refusal_facts(kind)
                .unwrap_or_else(|| panic!("{kind} is a namespace word with no classification"));
            assert_eq!(facts.kind, kind);
            assert!(
                facts.http_status >= 400 && facts.http_status < 500,
                "{kind}"
            );
            assert!(!facts.operator_action.is_empty(), "{kind}");
            assert!(facts.operator_action_note.len() > 40, "{kind}");
        }
        // The legacy baseline is the fifth row, keyed on the constant the refusal
        // raises: a row whose word had drifted would silently fall back to the
        // stage's `500`.
        let legacy = refusal_facts(forwarding::LEGACY_BASELINE)
            .expect("the pre-global baseline is classified too");
        assert_eq!(legacy.operator_action, DELETE_LEGACY_BASELINE);
        assert_eq!(
            RECORD_REFUSALS.len(),
            NAMESPACE_KINDS.len() + 1,
            "five rows: four namespace words and the legacy baseline"
        );
        let mut kinds: Vec<&str> = RECORD_REFUSALS.iter().map(|row| row.kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), RECORD_REFUSALS.len(), "no duplicate rows");
        // Object identity is the key, not a prefix: a lookalike kind is not classified.
        assert!(refusal_facts("forwarding_foreign_namespace_typo").is_none());
        assert!(refusal_facts("forwarding_foreign").is_none());
        assert!(refusal_facts("").is_none());
    }

    #[test]
    fn the_action_is_never_the_lifecycle_restart() {
        // `restart_process` answers an uncancellable worker. These refusals survive a
        // restart, so advising one would send the operator round a loop that ends at
        // the same file.
        for row in RECORD_REFUSALS {
            assert_ne!(row.operator_action, "restart_process", "{}", row.kind);
            assert!(
                !row.operator_action_note.contains("operator_action"),
                "{}: the note explains the action, it does not re-name the field",
                row.kind
            );
            // Every one of them wrote nothing, and the note has to say so: an
            // operator who believes a write happened will look for residue that does
            // not exist.
            assert!(
                row.operator_action_note.contains("wrote nothing")
                    || row.operator_action_note.contains("wrote no sysctl")
                    || row.operator_action_note.contains("cannot be migrated"),
                "{}: the note must state that nothing was written",
                row.kind
            );
        }
        // The two families give two different actions, because the repairs differ.
        assert_eq!(
            refusal_facts(forwarding::FOREIGN_NAMESPACE)
                .unwrap()
                .operator_action,
            refusal_facts(source_validation::FOREIGN_NAMESPACE)
                .unwrap()
                .operator_action
        );
        assert_ne!(
            refusal_facts(forwarding::FOREIGN_NAMESPACE)
                .unwrap()
                .operator_action,
            refusal_facts(forwarding::MISSING_NAMESPACE)
                .unwrap()
                .operator_action
        );
    }

    #[test]
    fn the_words_are_the_ones_the_records_raise() {
        // The closure that keeps this table honest: each row's word is the constant
        // the owning module raises, so a renamed constant cannot leave a dead row.
        assert_eq!(
            forwarding::FOREIGN_NAMESPACE,
            "forwarding_foreign_namespace"
        );
        assert_eq!(
            forwarding::MISSING_NAMESPACE,
            "forwarding_state_no_namespace"
        );
        assert_eq!(
            source_validation::FOREIGN_NAMESPACE,
            "source_validation_foreign_namespace"
        );
        assert_eq!(
            source_validation::UNKNOWN_STATE,
            "source_validation_state_no_namespace"
        );
        assert_eq!(
            NAMESPACE_KINDS.map(|kind| refusal_facts(kind).unwrap().http_status),
            [409; 4]
        );
    }
}
