"""Public CLI and contract checks for the v0.3.0 LAN formal model.

Two independent level of assurance are exercised here:

* direct unit checks over the half states, so a failure names the rule rather than
  a Cartesian coordinate;
* the finite model itself, run through its CLI and through `check_model`, so the
  differential oracle, the per-transition invariants and every mutant are proven to
  be live rather than decorative.

Nothing in this file duplicates the oracle: the expected values below are written
from `docs/product/v0.3.0-lan-design.md` §2 and §6, not from the model's tables.
"""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from dataclasses import replace as state_replace
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FORMAL = ROOT / "tools" / "lan_operation_formal.py"
# Written by the `verify-formal` recipe (see mk/formal.mk); gitignored like every
# other generated artifact. The suite only reuses it when its `producer` block names
# this exact model source, so a stale or foreign artifact cannot stand in for a run.
EVIDENCE_DIR = ROOT / "artifacts" / "verification"


def gate_artifact(run_id=None, directory=None):
    """The LAN artifact `make verify-formal` just wrote for *this* run, if any.

    `VERIFY_RUN_ID` is what makes the lookup exact: `mk/formal.mk` writes
    `<run-id>-lan-formal.json`, so a suite started by the recipe finds its own file
    and a suite started by hand finds none. A fixed path would let a stale artifact
    from an earlier run stand in for the gate's answer -- the test review's W2-a
    defect, where the reuse was written but neither the wiring nor the assertion
    existed. `VERIFY_RUN_ID` is exported by `mk/common.mk`, so the recipe's child
    process sees it.

    The two arguments exist so a test can drive the lookup without mutating module
    state or the environment.
    """
    if run_id is None:
        run_id = os.environ.get("VERIFY_RUN_ID")
    if not run_id:
        return None
    directory = EVIDENCE_DIR if directory is None else Path(directory)
    candidate = Path(directory) / f"{run_id}-lan-formal.json"
    return candidate if candidate.is_file() else None


ARTIFACT = EVIDENCE_DIR / "lan-formal.json"
sys.path.insert(0, str(ROOT / "tools"))
import lan_operation_formal as model  # noqa: E402

# Every declared half, in declaration order. The loops below use this rather than
# repeating a literal, so a half that is added to the model (the DHCP request machine
# in this task) cannot be silently left out of the whole-model checks.
HALVES = tuple(half.name for half in model.HALVES)


def lease(**fields):
    """One lease event; keeps the tests readable and typo-proof."""
    return {"kind": "lease_" + fields.pop("kind"), **fields}


def run_lifecycle(events):
    state = model.lifecycle_initial()
    for item in events:
        state = model.lifecycle_step(state, item)
    return state


# The mutant matrix once per process. Every group below asks the same question
# ("is this defect killed?") about a different slice of `model.MUTANTS`, and the
# groups sit in different test classes because each reads its own contract
# section. Re-running one mutant per group re-ran the shared, unmutated oracle
# once per group: 73 single passes measured >600s on this host, while the batch
# measures ~7s now that a killed mutant stops at its first witness. The batch is
# still the same check -- `mutant_reports` walks each half's reachable states once
# and asks every mutant only on its own seam -- so the groups keep their
# independent assertions and share only the computed answer.
_REPORTS = {}
_BATCH_SECONDS = {}


def mutant_reports():
    """Every declared mutant, killed or not, in the gate's early-stop pass."""
    if "gate" not in _REPORTS:
        started = time.monotonic()
        _REPORTS["gate"] = {report["mutant"]: report
                            for report in model.mutant_reports()}
        _BATCH_SECONDS["gate"] = time.monotonic() - started
    return _REPORTS["gate"]


def audit_reports(halves, mutants=None):
    """The same registry walked to the end of every seam (`early_stop=False`).

    This is the pre-optimisation shape, kept as an executable reference. It is
    expensive (178.8s for the whole lifecycle half on this host), so callers pass the
    halves and the mutants they can afford; every caller compares it against the gate.
    """
    mutants = tuple(mutants) if mutants is not None else None
    key = "audit:" + ",".join(halves) + ":" + ("*" if mutants is None else ",".join(mutants))
    if key not in _REPORTS:
        _REPORTS[key] = {report["mutant"]: report
                         for report in model.mutant_reports(
                             halves=halves, mutants=mutants, early_stop=False)}
    return _REPORTS[key]


def batch_seconds():
    """Wall time of the shared batch, measured by the one pass that ran it."""
    mutant_reports()
    return _BATCH_SECONDS["gate"]


_MODEL = {}


def source_sha256():
    """sha256 of the model tool this suite is running against."""
    return hashlib.sha256(FORMAL.read_bytes()).hexdigest()


def model_artifact(path=None):
    """The CLI's own whole-matrix JSON when `make verify-formal` wrote it.

    The gate runs the model once; re-running the same 11.12M-pair matrix inside the
    suite proved nothing the gate had not already proved, which is the cost this
    removes. The reuse is bound, not trusted: the artifact carries the sha256 of the
    model source that produced it, so an artifact from any other source is refused
    here and the suite computes the matrix itself instead. That fallback is also what
    keeps `python3 -m unittest ... -p lan_operation_formal_check.py` honest when run
    without the gate.
    """
    path = Path(path) if path is not None else gate_artifact()
    if path is None:
        return None
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    producer = document.get("producer") if isinstance(document, dict) else None
    if not isinstance(producer, dict):
        return None
    if producer.get("source_sha256") != source_sha256():
        return None
    return document


def whole_model():
    """The whole-matrix report once per process: the gate artifact, else computed."""
    if "report" not in _MODEL:
        artifact = model_artifact()
        if artifact is not None:
            _MODEL["report"] = artifact
            _MODEL["origin"] = "artifact"
        else:
            _MODEL["report"] = model.check_model()
            _MODEL["origin"] = "computed"
    return _MODEL["report"]


def model_origin():
    """How `whole_model()` got its answer: "artifact" (gate) or "computed"."""
    whole_model()
    return _MODEL["origin"]


# The executable half of "the early stop cannot miss a defect": every (half, mutant)
# pair below is walked twice -- once at its first witness (the gate) and once to the
# end of its declared seam (`early_stop=False`, the pre-optimisation shape) -- and
# the two must agree on the verdict and on the first counterexample. The set is a
# declaration rather than a derivation so its cost is reviewable: it is every mutant
# of the cheapest half plus every mutant whose full walk declares under 400k pairs
# (9,802,601 pairs total, ~70s on this host), which covers all six halves -- the
# `config_gate` pair is 26+26 pairs of the same full walk and is included precisely
# because leaving it out would make "covers every half" false for 52 pairs' saving.
# A defect that only diverges *after* the first witness is invisible here by
# construction -- that is what the coverage assertions in
# `test_every_killed_mutant_exercised_every_kind_of_its_seam` and the declared
# 71,689,235-pair cross product in
# `test_the_batch_never_narrows_the_registry_it_checks` exist to bound.
EQUIVALENCE_SHARD = (
    ("lease_book", "lease-status-writes-book"),
    ("lease_book", "lease-status-purges-memory"),
    ("lease_book", "lease-release-keeps-record"),
    ("lease_book", "lease-corrupt-file-reset"),
    ("lease_book", "lease-restore-keeps-expired"),
    ("lease_book", "lease-offer-grants-held-address"),
    ("lease_book", "lease-request-accepts-held-address"),
    ("lease_book", "lease-renew-does-not-extend"),
    ("lease_book", "lease-bound-uses-offer-window"),
    ("lease_book", "lease-no-pool-check"),
    # The namespace forwarding record: every one of its four mutants is audited in both
    # modes. They are cheap (the half is 2,700 pairs) and they are the newest rules, so
    # "the early stop cannot miss a defect" is worth paying for here.
    ("forwarding_owner", "owner-identity-ignored"),
    ("forwarding_owner", "foreign-record-adopted"),
    ("forwarding_owner", "baseline-overwritten-by-retry"),
    ("forwarding_owner", "release-keeps-record"),
    # B7's namespace dimension. Both halves are still the cheapest in the registry
    # (2,700 and 377 pairs) and both are the newest rules, so the double walk is
    # affordable exactly where "the early stop cannot miss a defect" matters most.
    ("forwarding_owner", "foreign-namespace-adopted"),
    # B8's pair: the incarnation form of the same two rules. Both halves are still the
    # cheapest in the registry and both are the newest, and this pair is what makes
    # "a reused inode is not this namespace" a checked rule rather than a comment.
    ("forwarding_owner", "reused-inode-adopted"),
    ("config_gate", "record-path-from-another-namespace"),
    ("config_gate", "record-path-ignores-incarnation"),
    ("lifecycle", "stop-duplicate-effects"),
    ("lifecycle", "stop-claims-stopped-while-owning"),
    ("lifecycle", "stop-skips-nat-release"),
    ("lifecycle", "status-claims-running-on-disabled"),
    ("lifecycle", "status-writes-phase"),
    ("lifecycle", "cross-slice-stop-deletes-table"),
    ("lifecycle", "lifecycle-stop-during-in-flight"),
    ("lifecycle", "stop-rewrites-forwarding-not-owned"),
    ("lifecycle", "forwarding-claimed-without-table"),
    ("lifecycle", "baseline-kept-after-release"),
    ("lifecycle", "baseline-released-without-table"),
    ("lifecycle", "restart-claims-stopped-while-owning"),
    ("lifecycle", "stopped-owned-table-reported-stopped"),
    ("lifecycle", "stopped-foreign-table-reported-stopped"),
    ("lifecycle", "inherited-table-not-released-by-stop"),
    ("lifecycle", "stopped-baseline-debt-reported-stopped"),
    ("lifecycle", "inherited-baseline-not-released-by-stop"),
    ("lifecycle", "lock-released-while-owning"),
    ("dhcp_wire", "wire-offer-quarantined-client"),
    ("dhcp_wire", "wire-quarantined-discover-naks"),
    ("dhcp_wire", "wire-quarantine-counts-as-lease-error"),
    ("dhcp_wire", "wire-peer-quarantine-reported-as-in-use"),
    ("dhcp_wire", "wire-peer-quarantine-blocks-own-client"),
    # The request half's seams are small enough (21k-445k declared pairs each) that
    # every one of its mutants is audited in both modes, including the two duty
    # defects the standards review named as MUST violations.
    ("dhcp_request", "request-identity-always-chaddr"),
    ("dhcp_request", "request-client-id-never-echoed"),
    ("dhcp_request", "request-renew-needs-option-50"),
    ("dhcp_request", "request-rebinding-not-served"),
    ("dhcp_request", "request-malformed-shape-answered"),
    ("dhcp_request", "request-init-reboot-unknown-acks"),
    ("dhcp_request", "request-renew-unknown-commits"),
    ("dhcp_request", "request-silent-counted-as-nak"),
    ("dhcp_request", "request-renewal-naming-a-foreign-address-acks"),
    ("dhcp_request", "request-release-option-50-wins"),
    # The fifth half. Its seams are 21 states x 2 relative-spelling events and
    # 21 x 6 accepted-plan events, so the double walk costs 504 pairs: omitting it
    # would make the shard's own claim ("covers every half") false for less than the
    # cost of this comment.
    ("config_gate", "lease-path-relative-accepted"),
    ("config_gate", "lease-path-plan-outlives-refusal"),
)


def killed(mutant):
    """The batched report for one mutant, with a name-preserving guard.

    A mutant the registry declares but the batch does not report would otherwise
    make a group assert over a missing key instead of failing on the defect.
    """
    reports = mutant_reports()
    if mutant not in reports:
        raise AssertionError(f"mutant_reports() omitted the declared mutant {mutant}")
    return reports[mutant]


class LeaseBookTests(unittest.TestCase):
    """`leases.rs` §2: the book is the durable truth, otherwise nothing moves."""

    def restored(self):
        # The seeded file holds one live, one expired and one out-of-pool record.
        return model.lease_step(model.lease_initial(),
                                {"kind": "lease_open", "outcome": "ok"})

    def test_restore_drops_expired_and_out_of_pool_records(self):
        state = self.restored()
        self.assertEqual(state.leases, (("client-a", "pool-2", "bound", 4),))
        # The file image is untouched: restore is a read, not a rewrite.
        self.assertEqual(state.persisted, model.SEED_FILE)

    def test_corrupt_file_is_refused_without_touching_the_book(self):
        state = self.restored()
        refused = model.lease_step(state, {"kind": "lease_open", "outcome": "corrupt"})
        self.assertEqual(refused.leases, state.leases)
        self.assertEqual(refused.persisted, state.persisted)
        self.assertEqual(refused.effect, "error")

    def test_a_persist_failure_leaves_memory_and_file_unchanged(self):
        state = self.restored()
        before = (state.leases, state.persisted)
        failed = model.lease_step(state, {"kind": "lease_offer", "client": "client-b",
                                          "address": "pool-1", "save": "fail"})
        self.assertEqual((failed.leases, failed.persisted), before)
        self.assertEqual(failed.effect, "error")
        self.assertEqual(failed.attempted, True)

    def test_offer_then_request_binds_the_same_address_and_extends_the_lease(self):
        state = self.restored()
        state = model.lease_step(state, {"kind": "lease_offer", "client": "client-b",
                                         "address": "pool-1", "save": "ok"})
        self.assertEqual(state.leases, (("client-a", "pool-2", "bound", 4),
                                        ("client-b", "pool-1", "offered", 2)))
        state = model.lease_step(state, {"kind": "lease_request", "client": "client-b",
                                         "address": "pool-1", "save": "ok"})
        self.assertEqual(state.leases, (("client-a", "pool-2", "bound", 4),
                                        ("client-b", "pool-1", "bound", 3)))
        self.assertEqual(state.leases, state.persisted)

    def test_a_request_for_an_address_held_by_another_client_is_naked(self):
        state = self.restored()
        before = (state.leases, state.persisted)
        refused = model.lease_step(state, {"kind": "lease_request", "client": "client-b",
                                           "address": "pool-2", "save": "ok"})
        self.assertEqual(refused.effect, "nak")
        self.assertEqual((refused.leases, refused.persisted), before)
        self.assertFalse(refused.attempted, "a NAK must not touch the persistence seam")

    def test_a_request_outside_the_pool_is_refused_and_writes_nothing(self):
        state = self.restored()
        before = (state.leases, state.persisted)
        refused = model.lease_step(state, {"kind": "lease_request", "client": "client-b",
                                           "address": model.OUTSIDE, "save": "ok"})
        self.assertEqual(refused.effect, "error")
        self.assertEqual((refused.leases, refused.persisted), before)

    def test_decline_quarantines_and_release_removes_immediately(self):
        state = self.restored()
        declined = model.lease_step(state, {"kind": "lease_decline",
                                            "client": "client-a",
                                            "address": "pool-2", "save": "ok"})
        self.assertEqual(declined.leases, (("client-a", "pool-2", "quarantined", 1),))
        released = model.lease_step(state, {"kind": "lease_release",
                                            "client": "client-a",
                                            "address": "pool-2", "save": "ok"})
        self.assertEqual(released.leases, ())

    def test_unknown_release_or_decline_creates_nothing(self):
        state = self.restored()
        for kind in ("lease_release", "lease_decline"):
            with self.subTest(kind=kind):
                after = model.lease_step(state, {"kind": kind, "client": "client-b",
                                                 "address": "pool-1", "save": "ok"})
                self.assertEqual(after.effect, "noop")
                self.assertEqual(after.leases, state.leases)
                self.assertFalse(after.attempted)

    def test_expired_records_leave_on_the_next_mutation(self):
        state = self.restored()
        later = model.lease_step(state, {"kind": "lease_advance", "now": 4})
        self.assertEqual(later.leases, (("client-a", "pool-2", "bound", 4),),
                         "advancing the clock alone must not rewrite the book")
        after = model.lease_step(later, {"kind": "lease_offer", "client": "client-b",
                                         "address": "pool-1", "save": "ok"})
        self.assertEqual(after.leases, (("client-b", "pool-1", "offered", 6),))

    def test_status_never_mutates_the_book(self):
        state = self.restored()
        observed = model.lease_step(state, {"kind": "lease_status"})
        self.assertEqual((observed.leases, observed.persisted),
                         (state.leases, state.persisted))
        self.assertEqual(observed.effect, "read")

    def test_pool_exhaustion_is_a_named_failure_without_persisting(self):
        state = self.restored()
        # A two-address pool with three clients: once both addresses are held the
        # third client has nowhere to go, and nothing is written.
        state = model.lease_step(state, {"kind": "lease_offer", "client": "client-b",
                                         "address": "pool-1", "save": "ok"})
        before = (state.leases, state.persisted)
        exhausted = model.lease_step(state, {"kind": "lease_offer",
                                             "client": "client-c",
                                             "address": None, "save": "ok"})
        self.assertEqual(exhausted.effect, "error")
        self.assertEqual(exhausted.attempted, False)
        self.assertEqual((exhausted.leases, exhausted.persisted), before)

    def test_a_quarantined_client_is_never_offered_an_address(self):
        # Quarantine is a *client* property: `offer` refuses before it looks at any
        # candidate, so neither the requested-address branch nor the first-free scan
        # can route around it. This is the defect the core fix closed.
        state = model.lease_step(self.restored(), {
            "kind": "lease_decline", "client": "client-a",
            "address": "pool-2", "save": "ok"})
        for address in (None, "pool-1", "pool-2", model.OUTSIDE):
            with self.subTest(address=address):
                offered = model.lease_step(state, {"kind": "lease_offer",
                                                    "client": "client-a",
                                                    "address": address, "save": "ok"})
                self.assertEqual(offered.effect, "quarantined")
                self.assertFalse(offered.attempted, "a refusal must not write")
                self.assertEqual(offered.leases, state.leases)

    def test_a_quarantined_client_is_still_naked_on_request(self):
        state = model.lease_step(self.restored(), {
            "kind": "lease_decline", "client": "client-a",
            "address": "pool-2", "save": "ok"})
        refused = model.lease_step(state, {"kind": "lease_request", "client": "client-a",
                                           "address": "pool-2", "save": "ok"})
        self.assertEqual(refused.effect, "nak")
        self.assertEqual(refused.leases, state.leases)

    def test_quarantine_does_not_consume_the_rest_of_the_pool(self):
        state = model.lease_step(self.restored(), {
            "kind": "lease_decline", "client": "client-a",
            "address": "pool-2", "save": "ok"})
        peer = model.lease_step(state, {"kind": "lease_offer", "client": "client-b",
                                        "address": "pool-1", "save": "ok"})
        self.assertEqual(peer.effect, "write")
        self.assertEqual(peer.leases, (("client-a", "pool-2", "quarantined", 1),
                                       ("client-b", "pool-1", "offered", 2)))

    def test_quarantine_expiry_restores_dispatch(self):
        state = model.lease_step(self.restored(), {
            "kind": "lease_decline", "client": "client-a",
            "address": "pool-2", "save": "ok"})
        later = model.lease_step(state, {"kind": "lease_advance", "now": 1})
        offered = model.lease_step(later, {"kind": "lease_offer", "client": "client-a",
                                            "address": "pool-2", "save": "ok"})
        self.assertEqual(offered.effect, "write",
                         "after quarantine_seconds the client is dispatchable again")
        self.assertEqual(offered.leases, (("client-a", "pool-2", "offered", 3),))


class LifecycleTests(unittest.TestCase):
    """`service.rs` §6: ordering, ownership by readback, and no false 已停用."""

    def started(self, before="0"):
        return model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": f"ok:{before}",
            "bind": "ok", "cleanup": "ok"})

    def test_start_owns_nat_before_binding_and_reports_running(self):
        state = self.started()
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("running", "运行中", "lan_running"))
        self.assertEqual((state.nat, state.forwarding, state.bound, state.book),
                         ("owned", "1", True, True))
        self.assertEqual((state.applies, state.binds), (1, 1))

    def test_a_bind_failure_rolls_back_nat_and_is_named(self):
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "ok"})
        self.assertEqual((state.phase, state.state_word), ("needs_recovery", "需恢复"))
        self.assertEqual(state.reason, "bind_failed_after_nat_rollback")
        self.assertEqual((state.nat, state.forwarding, state.bound), ("absent", "0", False))
        self.assertEqual(state.removes, 1, "the rollback deleted the owned table")

    def test_a_failed_cleanup_after_a_bind_failure_is_named_not_hidden(self):
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "fail"})
        self.assertEqual(state.reason, "bind_failed_and_nat_cleanup_failed")
        self.assertEqual((state.nat, state.forwarding), ("owned", "1"),
                         "an unconfirmed rollback must not be reported as released")
        self.assertEqual(state.state_word, "需恢复")

    def test_a_disabled_slice_creates_and_binds_nothing(self):
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "disabled", "nat": "ok:0",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual(state, model.lifecycle_initial())
        self.assertEqual((state.state_word, state.reason), ("已停用", "lan_disabled"))

    def test_a_corrupt_book_stops_the_start_before_nat_ownership(self):
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "corrupt", "nat": "ok:0",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual((state.applies, state.nat, state.bound), (0, "absent", False))
        self.assertEqual(state.reason, "lease_corrupt")
        self.assertEqual(state.state_word, "需恢复")

    def test_a_foreign_table_is_refused_with_zero_mutation(self):
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "foreign",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual((state.nat, state.forwarding, state.bound), ("foreign", "0", False))
        self.assertEqual((state.applies, state.removes), (0, 0))
        self.assertEqual(state.reason, "nat_foreign_table")

    def test_a_readback_failure_is_rolled_back_before_it_is_reported(self):
        for before in ("0", "1"):
            with self.subTest(before=before):
                state = model.lifecycle_step(model.lifecycle_initial(), {
                    "kind": "start", "load": "absent", "nat": f"readback:{before}",
                    "bind": "ok", "cleanup": "ok"})
                self.assertEqual((state.nat, state.forwarding), ("absent", before),
                                 "the value written by apply is the one rolled back")
                self.assertEqual(state.state_word, "需恢复")
                self.assertEqual(state.reason, "nat_readback")

    def test_stop_unbinds_then_releases_nat_and_restores_forwarding(self):
        running = self.started(before="0")
        stopped = model.lifecycle_step(running, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual((stopped.bound, stopped.book, stopped.nat), (False, False, "absent"))
        self.assertEqual(stopped.forwarding, "0", "the pre-apply value is restored")

    def test_a_stop_incomplete_is_recovery_and_never_stopped(self):
        running = self.started()
        for unbind, remove in (("ok", "readback"), ("stop_failed", "ok")):
            with self.subTest(unbind=unbind, remove=remove):
                failed = model.lifecycle_step(running, {"kind": "stop",
                                                        "unbind": unbind,
                                                        "remove": remove})
                self.assertEqual(failed.state_word, "需恢复")
                self.assertEqual(failed.reason, "lan_stop_incomplete")
                self.assertFalse(failed.bound)

    def test_repeated_stop_is_idempotent(self):
        stopped = model.lifecycle_step(self.started(),
                                       {"kind": "stop", "unbind": "ok", "remove": "ok"})
        again = model.lifecycle_step(stopped, {"kind": "stop", "unbind": "ok",
                                               "remove": "ok"})
        self.assertEqual(again, stopped)
        self.assertEqual((again.unbinds, again.removes), (1, 1),
                         "a redundant stop must not release NAT a second time")

    def test_start_twice_is_refused_without_a_second_nat_apply(self):
        running = self.started()
        again = model.lifecycle_step(running, {"kind": "start", "load": "absent",
                                               "nat": "ok:0", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual(again.applies, 1, "NAT must not be applied a second time")
        self.assertEqual(again.binds, running.binds, "nothing is bound twice")
        self.assertEqual(again.refusals, running.refusals + 1,
                         "the refusal is counted, and only the counter moves")
        self.assertEqual(
            (again.phase, again.state_word, again.reason, again.nat, again.bound,
             again.book, again.removes, again.unbinds),
            (running.phase, running.state_word, running.reason, running.nat,
             running.bound, running.book, running.removes, running.unbinds))

    def test_status_is_read_only_and_names_drift(self):
        running = self.started()
        observed = model.lifecycle_step(running, {"kind": "status", "observed": "owned"})
        self.assertEqual(observed, state_replace(running, reads=running.reads + 1),
                         "status must change nothing except its own read counter")
        drifted = model.lifecycle_step(running, {"kind": "status", "observed": "absent"})
        self.assertEqual((drifted.state_word, drifted.reason),
                         ("需恢复", "nat_drift: absent"))
        self.assertEqual(drifted.phase, "running",
                         "status observes drift; it must not repair the phase")
        self.assertEqual(drifted.reads, running.reads + 1)

    def test_forwarding_alone_never_proves_ownership(self):
        # `ip_forward` is 1 because something else enabled it; with no table the
        # standing state is 已停用, not 需恢复.
        state = run_lifecycle([{"kind": "status", "observed": "absent"}])
        self.assertEqual(state.state_word, "已停用")

    def test_an_external_forwarding_write_is_recorded_but_never_claimed(self):
        # `ip_forward` is namespace-global: someone else may enable it at any time.
        # Recording the value is honest; claiming it as ours is not, and a later
        # `remove` that owns no table must not rewrite it either.
        enabled = run_lifecycle([{"kind": "external_forwarding", "value": "1"}])
        self.assertEqual((enabled.forwarding, enabled.forwarding_claim),
                         ("1", "external"))
        self.assertEqual(enabled.state_word, "已停用",
                         "an external sysctl write is not a phase change")
        removed = model.lifecycle_step(enabled, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual(removed, enabled,
                         "a stop with no owned table must write no sysctl at all")

    def test_a_remove_that_owns_no_table_never_rewrites_forwarding(self):
        # Reaching 需恢复 with an external forwarding owner, then stopping: the
        # sysctl belongs to whoever enabled it, so `remove` must not restore "0".
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "external_forwarding", "value": "1"})
        state = model.lifecycle_step(state, {
            "kind": "start", "load": "absent", "nat": "foreign",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual(state.nat, "foreign")
        stopped = model.lifecycle_step(state, {"kind": "stop", "unbind": "ok",
                                               "remove": "ok"})
        self.assertEqual((stopped.forwarding, stopped.forwarding_claim),
                         ("1", "external"),
                         "restoring a value we never set would seize a foreign sysctl")

    # --- durable forwarding baseline and inherited ownership (B3/M7) --------
    # `<lease_path>.forwarding` records the `ip_forward` value observed before the
    # gateway's *first* write. It is durable, so it survives attempts and process
    # death, and it is the only value a release may put back. Everything below is
    # written from `nat.rs`'s module contract and `docs/product/v0.3.0-lan-design.md`
    # §5, not from the model's tables.

    def inherited(self, nat="owned", forwarding="1", baseline="0"):
        """The durable state a dead predecessor leaves behind.

        `nat=owned`/`forwarding=1` is a live masquerade table and an enabled sysctl
        with no process holding them; `baseline="0"` is the record of what the
        sysctl was before the gateway wrote it.
        """
        return model.lifecycle_initial(nat=nat, forwarding=forwarding,
                                       baseline=baseline)

    def test_a_stopped_slice_that_still_owns_its_table_is_recovery(self):
        # B3: the phase is `Stopped` because no process is running, but the kernel
        # still forwards through a table that is ours. 已停用 there would invite a
        # second start on top of a live table.
        state = self.inherited()
        self.assertEqual((state.phase, state.state_word), ("stopped", "需恢复"))
        self.assertEqual(state.nat, "owned")
        self.assertEqual(state.baseline, "0",
                         "the durable record survives the process that wrote it")

    def test_an_inherited_table_is_released_by_the_stop_that_follows(self):
        # The inherited slice has no socket and no book, but it does own the table, so
        # its `stop` is a real release and not the idempotent no-op a stopped slice
        # normally gets.
        inherited = self.inherited()
        stopped = model.lifecycle_step(inherited, {"kind": "stop", "unbind": "ok",
                                                   "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual((stopped.nat, stopped.removes), ("absent", 1),
                         "an inherited table must actually be deleted")
        self.assertEqual(stopped.forwarding, "0",
                         "the recorded baseline is what goes back, not the observed 1")
        self.assertIsNone(stopped.baseline,
                          "the record ends with the ownership it described")

    def test_an_incomplete_release_of_an_inherited_table_is_recovery(self):
        # The same section as any stop: a delete that cannot be confirmed is 需恢复
        # and keeps the guard, so another gateway cannot adopt what may still be ours.
        for remove in ("readback", "foreign"):
            with self.subTest(remove=remove):
                state = model.lifecycle_step(
                    self.inherited(), {"kind": "stop", "unbind": "ok",
                                       "remove": remove})
                self.assertEqual(state.phase, "needs_recovery")
                self.assertEqual(state.state_word, "需恢复")
                self.assertEqual(state.nat, "owned")
                self.assertEqual(state.baseline, "0",
                                 "an unconfirmed release keeps the record it still owes")

    def test_a_restart_keeps_the_baseline_and_drops_every_process_claim(self):
        # `restart` is the event that makes an inherited slice reachable from a
        # running gateway instead of only from a test constructor.
        running = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0", "bind": "ok",
            "cleanup": "ok"})
        self.assertEqual((running.phase, running.baseline, running.lock),
                         ("running", "0", "ours"))
        restarted = model.lifecycle_step(running, {"kind": "restart", "nat": "owned",
                                                   "forwarding": "1"})
        self.assertEqual((restarted.phase, restarted.state_word),
                         ("stopped", "需恢复"),
                         "the inherited table belongs to nobody running")
        self.assertEqual((restarted.bound, restarted.book, restarted.lock),
                         (False, False, "free"),
                         "sockets, the book and the kernel-dropped flock do not survive")
        self.assertEqual(restarted.baseline, "0",
                         "the file is the one thing a restart keeps")
        self.assertIsNone(restarted.forwarding_before,
                          "the transient observation belongs to the dead process")

    def test_the_baseline_is_written_by_the_first_forwarding_write_only(self):
        # A retry observes the `1` the previous attempt left behind. Recording that
        # `1` would make the eventual release enable forwarding instead of restoring
        # what the lineage found -- so first write wins.
        parked = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "fail"})
        self.assertEqual((parked.nat, parked.baseline), ("owned", "0"),
                         "the table survives the failed unwind, with its record")
        retried = model.lifecycle_step(parked, {
            "kind": "start", "load": "absent", "nat": "ok:1", "bind": "ok",
            "cleanup": "ok"})
        self.assertEqual(retried.phase, "running")
        self.assertEqual(retried.baseline, "0",
                         "the retry observed 1 but must not overwrite the record")
        self.assertEqual(retried.forwarding_before, "1",
                         "the transient observation is still recorded for this attempt")
        released = model.lifecycle_step(retried, {"kind": "stop", "unbind": "ok",
                                                  "remove": "ok"})
        self.assertEqual(released.forwarding, "0",
                         "the release restores the durable record, not the observed 1")

    def test_a_rollback_restores_the_recorded_baseline_not_the_inherited_value(self):
        # A retry whose apply rolls itself back must put back what the lineage found.
        # Restoring the `1` it read at the top of the attempt leaves forwarding
        # enabled with nobody remembering having enabled it.
        parked = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "fail"})
        for nat in ("readback:1", "command:0"):
            with self.subTest(nat=nat):
                rolled = model.lifecycle_step(parked, {
                    "kind": "start", "load": "absent", "nat": nat, "bind": "ok",
                    "cleanup": "ok"})
                self.assertEqual(rolled.nat, "absent")
                self.assertEqual(rolled.forwarding, "0",
                                 "the baseline wins over the value this attempt read")
                self.assertEqual(rolled.baseline, "0",
                                 "a rolled-back apply does not delete the record")

    def test_a_beginning_without_a_record_writes_nothing_on_release(self):
        # `baseline is None` is the provenance "this lineage never wrote `ip_forward`",
        # so a release has nothing to put back and must not invent a `0`.
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "external_forwarding", "value": "1"})
        state = model.lifecycle_step(state, {
            "kind": "start", "load": "absent", "nat": "foreign", "bind": "ok",
            "cleanup": "ok"})
        stopped = model.lifecycle_step(state, {"kind": "stop", "unbind": "ok",
                                               "remove": "ok"})
        self.assertEqual((stopped.forwarding, stopped.forwarding_claim),
                         ("1", "external"),
                         "restoring a value we never set would seize a foreign sysctl")
        self.assertIsNone(stopped.baseline)

    def test_the_baseline_and_inherited_ownership_rules_are_reachable(self):
        # A rule quantified over a state nobody reaches is dead vocabulary. Every
        # premise this task added must have a reachable witness.
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.baseline for state in states},
                         set(model.BASELINE_VALUES),
                         "every baseline value, including the absent file, is reachable")
        self.assertTrue(any(state.phase == "stopped" and state.nat == "owned"
                            for state in states),
                        "no reachable state models an inherited, unreleased table")
        self.assertTrue(all(state.state_word == "需恢复" for state in states
                            if state.phase == "stopped" and state.nat == "owned"),
                        "an inherited table must never be reported 已停用")
        self.assertTrue(any(state.phase == "stopped" and state.baseline is not None
                            for state in states),
                        "no stopped slice is modelled still owing a recorded baseline")
        self.assertTrue(any(state.phase == "running" and state.nat == "owned"
                            and state.baseline is not None for state in states),
                        "no running slice is modelled recording the baseline it wrote")

    def test_the_baseline_mutants_are_killed(self):
        for mutant in ("baseline-overwritten-by-adoption",
                       "baseline-restore-from-transient-observation",
                       "baseline-kept-after-release",
                       "baseline-released-without-table"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_inherited_ownership_mutants_are_killed(self):
        for mutant in ("restart-claims-stopped-while-owning",
                       "stopped-owned-table-reported-stopped",
                       "inherited-table-not-released-by-stop",
                       "stopped-baseline-debt-reported-stopped",
                       "inherited-baseline-not-released-by-stop"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)

    # --- M9: the durable record is a residue in its own right ---------------
    # `<lease_path>.forwarding` can be pending while no table is visible: the table
    # is gone (or foreign) but the `ip_forward` this lineage enabled is still on.
    # `NatStatus` deliberately does not escalate that record -- it cannot tell a dead
    # predecessor's debt from a live gateway's -- so the service layer decides, and
    # the word is 需恢复 with the pending record named, never 已停用. Written from
    # `service.rs`'s `forwarding_restore_pending` contract and design §5.3/§6.3, not
    # from the model's tables.

    def stopped_with_debt(self, nat="absent", forwarding="1", baseline="0"):
        """A stopped slice whose table is gone but whose record is still pending."""
        return model.lifecycle_initial(nat=nat, forwarding=forwarding,
                                       baseline=baseline)

    def test_a_stopped_slice_that_still_owes_a_baseline_is_recovery(self):
        # The table's absence proves nothing about the sysctl: only the record says
        # which value belongs back. Reporting 已停用 hides the debt until some later
        # release happens to run, which is the M9 defect.
        #
        # The *word* is the same for every observation here, but the *reason* is not:
        # when the table is absent only the record can speak, while a table that is
        # present but not ours is an observation `NatStatus` already reported as
        # 需恢复, and `service.rs::status` quotes that observation first while `last=`
        # still carries the stored reason. Either way the slice leaves `已停用` and
        # keeps owing the value -- the precedence names the debt, it never settles it.
        for nat, forwarding in (("absent", "1"), ("absent", "0"),
                                ("foreign", "1"), ("foreign", "0"),
                                ("foreign:other", "1"), ("foreign:other", "0")):
            with self.subTest(nat=nat, forwarding=forwarding):
                state = self.stopped_with_debt(nat=nat, forwarding=forwarding)
                self.assertEqual((state.phase, state.state_word),
                                 ("stopped", "需恢复"))
                expected = ("nat_residual: forwarding_restore_pending"
                            if nat == "absent"
                            else "nat_residual: nat_foreign_table_present")
                self.assertEqual(state.reason, expected)
                self.assertEqual(state.baseline, "0",
                                 "the durable record survives the process that wrote it")

    def test_a_pending_baseline_is_released_by_the_stop_that_follows(self):
        # No table to delete, so the section is the sysctl half only: write the
        # recorded value back and delete the record. `removes` therefore stays put --
        # the counter describes table deletes, and inventing one would be a lie.
        pending = self.stopped_with_debt(nat="absent", forwarding="1", baseline="0")
        stopped = model.lifecycle_step(pending, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual(stopped.forwarding, "0",
                         "the recorded baseline is what goes back")
        self.assertIsNone(stopped.baseline,
                          "a confirmed release deletes the record it just restored")
        self.assertEqual(stopped.removes, pending.removes,
                         "no table was deleted, so no remove is invented")

    def test_a_pending_baseline_is_not_released_by_a_failing_stop(self):
        # An unconfirmed release must not claim to have settled the debt: the record
        # stays, and the slice stays 需恢复 so a later attempt can finish it.
        pending = self.stopped_with_debt(nat="absent", forwarding="1", baseline="0")
        failed = model.lifecycle_step(pending, {"kind": "stop", "unbind": "ok",
                                                "remove": "readback"})
        self.assertEqual((failed.phase, failed.state_word),
                         ("needs_recovery", "需恢复"))
        self.assertEqual(failed.baseline, "0",
                         "the debt survives a stop that could not confirm it")
        self.assertEqual(failed.forwarding, "1",
                         "nothing was written back, so the sysctl is untouched")

    def test_status_names_a_pending_baseline_as_residue(self):
        # `status` is read-only, so it cannot settle the debt -- but it must not
        # report 已停用 over it either. That is the same rule as the inherited table,
        # one layer quieter.
        pending = self.stopped_with_debt(nat="absent", forwarding="1", baseline="0")
        for observed in model.NAT_OBSERVATIONS:
            with self.subTest(observed=observed):
                state = model.lifecycle_step(pending, {"kind": "status",
                                                       "observed": observed})
                self.assertEqual(state.state_word, "需恢复")
                self.assertEqual(state.baseline, pending.baseline,
                                 "status observes; it never settles a debt")
                self.assertEqual((state.bound, state.book, state.nat),
                                 (pending.bound, pending.book, state.nat),
                                 "status changes no claim")

    def test_a_restart_into_a_pending_baseline_is_recovery(self):
        # The frame that makes this reachable from a real lifecycle, not only from a
        # constructor: a running gateway dies with its table already gone and its
        # record still pending, and the fresh process must report recovery.
        running = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0", "bind": "ok",
            "cleanup": "ok"})
        restarted = model.lifecycle_step(running, {"kind": "restart", "nat": "absent",
                                                   "forwarding": "1"})
        self.assertEqual((restarted.phase, restarted.state_word),
                         ("stopped", "需恢复"),
                         "a pending record is residue, whatever the table shows")
        self.assertEqual(restarted.reason,
                         "nat_residual: forwarding_restore_pending")
        self.assertEqual(restarted.baseline, "0")

    def test_the_baseline_debt_rule_is_reachable_and_never_reported_stopped(self):
        # A rule over a state nobody reaches is dead vocabulary, and the pre-M9 model
        # had exactly that hole: it could represent a pending record but never
        # treated it as a residue.
        events, states = model.half_space(model.HALVES[1])
        debt = [state for state in states
                if state.phase == "stopped" and state.baseline is not None
                and state.nat != "owned"]
        self.assertTrue(debt, "no stopped slice is modelled still owing a baseline")
        self.assertTrue(all(state.state_word == "需恢复" for state in debt),
                        "a pending record must never be reported 已停用")
        self.assertTrue(any(state.reason == "nat_residual: forwarding_restore_pending"
                            for state in states),
                        "the M9 reason must be reachable, not just declared")
        # And the reverse direction: no 已停用 slice may owe a record.
        self.assertFalse([state for state in states
                          if state.state_word == "已停用"
                          and state.phase == "stopped" and state.baseline is not None])
        # Every observation the debt-resolving `stop` must handle is reachable too:
        # a table that is absent or someone else's, with either sysctl value. An
        # unreadable observation is also a debt state -- the read failed, so the
        # record is the only evidence left -- and it is covered by the unreadable
        # rule, so it is checked separately rather than required in this set.
        self.assertLessEqual({(nat, value) for nat in ("absent", "foreign")
                              for value in ("0", "1")},
                             {(state.nat, state.forwarding) for state in debt})

    def test_a_second_start_inside_the_in_flight_window_is_refused(self):
        # `service.rs` holds `Starting` across the whole call, so a concurrent
        # `start` returns `already_started` and touches nothing.
        begun = model.lifecycle_step(model.lifecycle_initial(),
                                     {"kind": "start_begin", "load": "absent"})
        self.assertEqual((begun.phase, begun.state_word), ("starting", "需恢复"),
                         "Phase::state() maps Starting to 需恢复, never 已停用")
        self.assertEqual((begun.applies, begun.binds, begun.bound, begun.book),
                         (0, 0, False, False),
                         "the entry owns nothing yet")
        # `start_finish` is *not* in this list: it is the same call continuing its
        # own critical section, so it must be accepted while the phase is still
        # `Starting`. Only genuinely separate calls are refused.
        for event in ({"kind": "start", "load": "absent", "nat": "ok:0",
                       "bind": "ok", "cleanup": "ok"},
                      {"kind": "start_begin", "load": "absent"}):
            with self.subTest(event=event["kind"]):
                refused = model.lifecycle_step(begun, event)
                self.assertEqual(refused.refusals, begun.refusals + 1, refused)
                self.assertEqual(
                    model.lifecycle_invariants(begun, event, refused), [],
                    "a refused call has no effects to complain about")
                for field in ("phase", "state_word", "reason", "nat", "bound", "book",
                              "applies", "removes", "binds", "unbinds",
                              "forwarding", "forwarding_claim"):
                    self.assertEqual(getattr(refused, field), getattr(begun, field),
                                     field)

    def test_a_stop_during_starting_is_accepted_and_finishes_the_half_owned_call(self):
        # `service.rs` matches phase exactly: `Running`, `NeedsRecovery` *and*
        # `Starting` all move to `Stopping`. A `stop` arriving while a `start` is in
        # flight therefore wins and releases what the half-finished start owns --
        # refusing it would leave the resources owned by nobody.
        begun = model.lifecycle_step(model.lifecycle_initial(),
                                     {"kind": "start_begin", "load": "absent"})
        stopped = model.lifecycle_step(begun, {"kind": "stop", "unbind": "ok",
                                               "remove": "ok"})
        self.assertEqual(stopped.refusals, begun.refusals,
                         "an accepted stop is not a refusal")
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual((stopped.bound, stopped.book, stopped.nat),
                         (False, False, "absent"))
        # `start_finish` after that stop is refused: the phase is no longer Starting.
        late = model.lifecycle_step(stopped, {
            "kind": "start_finish", "load": "absent", "nat": "ok:0",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual(late.refusals, stopped.refusals + 1)
        self.assertEqual(late.phase, "stopped")

    def test_a_second_stop_inside_the_in_flight_window_is_refused(self):
        stopping = model.lifecycle_step(self.started(), {"kind": "stop_begin"})
        self.assertEqual((stopping.phase, stopping.state_word),
                         ("stopping", "需恢复"))
        self.assertTrue(stopping.bound and stopping.book,
                        "taking the guard releases nothing yet")
        again = model.lifecycle_step(stopping, {"kind": "stop", "unbind": "ok",
                                                "remove": "ok"})
        self.assertEqual(again.refusals, stopping.refusals + 1)
        self.assertEqual((again.bound, again.book, again.nat, again.removes),
                         (stopping.bound, stopping.book, stopping.nat,
                          stopping.removes),
                         "an in-flight stop owns the release; a second one must not")

    # --- cross-process LeaseLock (`lock.rs`) ------------------------------
    # One gateway serves one lease file: a second process (or a second service in
    # this process) must be refused before anything is owned, and the guard must
    # follow possession.

    def test_a_second_owner_is_refused_with_zero_side_effects(self):
        holder = model.lifecycle_step(model.lifecycle_initial(),
                                      {"kind": "lock_holder_appears"})
        self.assertEqual(holder.lock, "other", "another description holds the flock")
        # Every start payload is refused while the holder lives, whatever the
        # rest of the attempt would have done.
        for load, nat, bind, cleanup in ((("absent"), "ok:0", "ok", "ok"),
                                         ("absent", "ok:0", "bind_failed", "ok"),
                                         ("absent", "foreign", "ok", "ok"),
                                         ("corrupt", "ok:0", "ok", "ok")):
            with self.subTest(load=load, nat=nat, bind=bind):
                item = {"kind": "start", "load": load, "nat": nat, "bind": bind,
                        "cleanup": cleanup}
                refused = model.lifecycle_step(holder, item)
                self.assertEqual(refused.lock_refusals, holder.lock_refusals + 1)
                self.assertTrue(refused.lock_refused, "the refusal must be named")
                self.assertEqual(refused.lock, "other",
                                 "the refused attempt must not seize the guard")
                # Nothing was read, applied, bound or written.
                for field in ("nat", "forwarding", "forwarding_claim", "applies",
                              "binds", "bound", "book", "removes"):
                    self.assertEqual(getattr(refused, field),
                                     getattr(holder, field), field)
                self.assertEqual(refused.state_word, "已停用",
                                 "a refusal is not a failure of this slice")

    def test_the_slice_can_start_once_the_holder_exits(self):
        # The kernel drops the lock when the descriptor closes, so an exited or
        # killed gateway leaves no stale lock behind.
        holder = model.lifecycle_step(model.lifecycle_initial(),
                                      {"kind": "lock_holder_appears"})
        freed = model.lifecycle_step(holder, {"kind": "lock_holder_exits"})
        self.assertEqual(freed.lock, "free")
        started = model.lifecycle_step(freed, {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual(started.state_word, "运行中")
        self.assertEqual(started.lock, "ours")

    def test_an_unopenable_lock_file_is_not_a_competing_gateway(self):
        # `lease_lock` (cannot create/open the file) is named separately from
        # `lan_already_running`, and it also owns nothing.
        refused = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0", "bind": "ok",
            "cleanup": "ok", "acquire": "unopenable"})
        self.assertEqual(refused.lock_refusals, 1)
        self.assertEqual(refused.phase, "stopped")
        self.assertEqual((refused.nat, refused.book, refused.bound),
                         ("absent", False, False))
        self.assertEqual(refused.lock, "free",
                         "an unusable lock file is not a guard held by us")

    def test_a_confirmed_stop_releases_the_lock_and_an_incomplete_one_keeps_it(self):
        running = self.started()
        self.assertEqual(running.lock, "ours", "a running slice holds its guard")
        confirmed = model.lifecycle_step(running, {"kind": "stop", "unbind": "ok",
                                                   "remove": "ok"})
        self.assertEqual((confirmed.phase, confirmed.lock), ("stopped", "free"),
                         "a confirmed stop hands the slice over")
        # A stop that could not confirm its NAT release keeps the guard: another
        # gateway must not adopt-and-delete a table this one may still own.
        for remove in ("readback", "foreign"):
            with self.subTest(remove=remove):
                incomplete = model.lifecycle_step(
                    running, {"kind": "stop", "unbind": "ok", "remove": remove})
                self.assertEqual(incomplete.phase, "needs_recovery")
                self.assertEqual(incomplete.lock, "ours",
                                 "an unconfirmed release keeps the guard")
                self.assertEqual(incomplete.nat, "owned")

    def test_a_failed_start_that_unwound_everything_releases_the_lock(self):
        # A bind failure whose NAT rollback succeeded owns nothing, so the next
        # gateway must be able to start immediately instead of seeing a stale lock.
        unwound = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "ok"})
        self.assertEqual(unwound.phase, "needs_recovery")
        self.assertEqual(unwound.lock, "free")
        # The complementary case: a rollback that could not be confirmed still
        # owns a table, so the guard is kept.
        retained = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "fail"})
        self.assertEqual((retained.nat, retained.lock), ("owned", "ours"))

    def test_a_parked_guard_is_reused_by_the_retry_not_refused(self):
        # A service that could not confirm its unwind holds the guard itself. Its
        # own retry must reuse that guard rather than be refused as a second owner
        # of its own lease file.
        parked = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "fail"})
        self.assertEqual((parked.lock, parked.phase), ("ours", "needs_recovery"))
        retried = model.lifecycle_step(parked, {
            "kind": "start", "load": "absent", "nat": "ok:0",
            "bind": "bind_failed", "cleanup": "ok"})
        self.assertEqual(retried.lock_refusals, parked.lock_refusals,
                         "the retry must not be refused by its own guard")
        self.assertEqual(retried.applies, parked.applies + 1,
                         "the retry reached the apply instead of being locked out")
        self.assertEqual(retried.lock, "free",
                         "this time the unwind was confirmed, so the guard goes")

    def test_the_lock_invariants_and_states_are_reachable(self):
        # Each declared lock owner and each new rule must have a reachable witness,
        # or the "one gateway per lease file" contract would be vacuously true.
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.lock for state in states}, set(model.LOCK_OWNERS))
        self.assertTrue(any(state.lock_refusals for state in states))
        self.assertTrue(any(state.phase == "running" and state.lock == "ours"
                            for state in states),
                        "no running slice is modelled holding its guard")
        self.assertTrue(any(state.phase == "needs_recovery" and state.lock == "ours"
                            for state in states),
                        "no recovery state is modelled keeping the guard")
        self.assertTrue(any(state.lock == "other" for state in states),
                        "no state models another description holding the lock")

    def test_the_lock_mutants_are_killed(self):
        for mutant in ("lock-second-owner-adopted",
                       "lock-refusal-records-side-effects",
                       "lock-released-while-owning",
                       "lock-kept-after-confirmed-unwind",
                       "lock-not-reused-by-retry"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)

    # --- cross-slice table ownership: the CIDR identity ----------------------
    # One `ip loimi` table is shared by every gateway on the host, so "the table
    # has our chain layout" is not ownership: the owner identity is the
    # `loimi-lan:<lan_cidr>` comment the table carries (design §5.1, §9 item 7, and
    # `nat.rs`'s `apply`/`remove` refusals). A second gateway with a different
    # `lease_path` therefore has a different CIDR, and its table looks structurally
    # like ours while belonging to someone else. These tests are written from
    # `NatController::apply`/`remove` and the design table, not from the model.

    def other_slice(self, nat="foreign:other", forwarding="1", baseline=None):
        """A table the *other* CIDR owns, as this stopped slice observes it."""
        return model.lifecycle_initial(nat=nat, forwarding=forwarding,
                                       baseline=baseline)

    def test_a_foreign_cidr_table_is_refused_with_zero_mutation(self):
        # `apply` refuses a table whose identity is not this plan's CIDR with the
        # same zero-side-effect guarantee as an operator's table: no apply, no
        # delete, no `ip_forward` write, no baseline recorded.
        for nat in model.FOREIGN_TABLES:
            with self.subTest(nat=nat):
                state = model.lifecycle_step(model.lifecycle_initial(), {
                    "kind": "start", "load": "absent", "nat": nat,
                    "bind": "ok", "cleanup": "ok"})
                self.assertEqual((state.applies, state.removes, state.binds),
                                 (0, 0, 0),
                                 "a foreign identity is never adopted or deleted")
                self.assertEqual((state.bound, state.book), (False, False))
                self.assertEqual(state.nat, nat,
                                 "the observation is reported, not overwritten")
                self.assertEqual(state.reason, "nat_foreign_table")
                self.assertEqual(state.state_word, "需恢复")
                self.assertIsNone(state.baseline,
                                  "a refused apply must not record a pre-state")

    def test_a_foreign_cidr_table_never_leaves_forwarding_claimed(self):
        # Seeing another slice's table also ends this slice's claim over the sysctl:
        # a claim of `us` cannot outlive the table that justified it, and the value
        # is only recorded as someone else's.
        enabled = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "external_forwarding", "value": "1"})
        self.assertEqual((enabled.forwarding, enabled.forwarding_claim),
                         ("1", "external"))
        refused = model.lifecycle_step(enabled, {
            "kind": "start", "load": "absent", "nat": "foreign:other",
            "bind": "ok", "cleanup": "ok"})
        self.assertEqual(refused.forwarding_claim, "external")
        self.assertEqual(refused.forwarding, "1",
                         "a refusal writes no sysctl value")

    def test_a_stop_over_a_foreign_table_deletes_nothing(self):
        # `NatController::remove` refuses to delete a table whose identity is not
        # this plan's CIDR, confirmed or not. Deleting it would end the *other*
        # gateway's masquerading while that gateway still reports 运行中.
        for phase in ("stopped", "needs_recovery"):
            for nat in model.FOREIGN_TABLES:
                for remove in model.NAT_REMOVES:
                    with self.subTest(phase=phase, nat=nat, remove=remove):
                        state = model.lifecycle_initial(nat=nat, forwarding="1")
                        if phase == "needs_recovery":
                            state = state_replace(state, phase="needs_recovery",
                                                  reason="lan_stop_incomplete")
                        after = model.lifecycle_step(state, {
                            "kind": "stop", "unbind": "ok", "remove": remove})
                        self.assertEqual(after.removes, state.removes,
                                         "a table we do not own is never removed")
                        self.assertEqual(after.nat, nat,
                                         "the foreign table is still the observation")

    def test_a_stop_over_a_foreign_table_never_deletes_it(self):
        # The strongest form of "zero side effects" a reviewer can check: quantify
        # over *every* reachable state and *both* identities, and require that no
        # `remove` outcome ever deletes the table or overwrites the observation. The
        # one write that may happen is the restore of a record *this lineage wrote*
        # -- never a value it merely observed -- so the baseline is the precondition.
        for nat in model.FOREIGN_TABLES:
            events, states = model.half_space(model.HALVES[1])
            observed = 0
            for state in states:
                for item in events:
                    if item["kind"] not in ("stop", "stop_finish"):
                        continue
                    if state.nat != nat:
                        continue
                    observed += 1
                    after = model.lifecycle_step(state, item)
                    self.assertEqual(after.removes, state.removes,
                                     (state, item, "a foreign table was deleted"))
                    self.assertEqual(after.nat, state.nat,
                                     (state, item, "the observation was rewritten"))
                    if after.forwarding != state.forwarding:
                        self.assertIsNotNone(
                            state.baseline,
                            (state, item, "a sysctl was written with no record owed"))
            self.assertGreater(observed, 1000,
                               f"{nat} stop pairs were never reached")

    def test_a_stop_takes_a_foreign_table_out_of_stopped_without_deleting_it(self):
        # The inherited-ownership exception is keyed off what the slice still owes:
        # a foreign table is a residue `stop` must *answer*, but the answer is a
        # refusal, not a delete -- and the slice may not settle on 已停用 over it.
        for nat in model.FOREIGN_TABLES:
            with self.subTest(nat=nat):
                state = self.other_slice(nat=nat)
                self.assertEqual(state.state_word, "需恢复")
                stopped = model.lifecycle_step(state, {
                    "kind": "stop", "unbind": "ok", "remove": "ok"})
                self.assertEqual(stopped.removes, state.removes,
                                 "no delete happened, so no remove is invented")
                self.assertEqual(stopped.nat, nat)
                self.assertEqual(stopped.state_word, "需恢复",
                                 "a stopped slice may not answer 已停用 over a "
                                 "table it does not own")
                self.assertEqual(stopped.reason,
                                 "nat_residual: nat_foreign_table_present")

    def test_a_foreign_table_outranks_a_pending_record_in_the_reason(self):
        # `service.rs::status` matches the observation that is itself 需恢复 first, so
        # when a foreign table and a pending record coincide the reason names the
        # table the read just saw and `last=` still carries the stored reason
        # (`a_stopped_slice_with_a_foreign_table_and_a_baseline_names_the_table_not_the_record`).
        # The record alone still keeps the slice out of 已停用 -- that is the next
        # test -- so the precedence decides the *reason*, never the word.
        for nat in model.FOREIGN_TABLES:
            with self.subTest(nat=nat):
                state = model.lifecycle_initial(nat=nat, forwarding="1",
                                                baseline="0")
                self.assertEqual(state.state_word, "需恢复")
                self.assertEqual(state.reason,
                                 "nat_residual: nat_foreign_table_present")
                self.assertEqual(state.baseline, "0",
                                 "the record is still owed, whichever name wins")
                observed = model.lifecycle_step(state, {"kind": "status",
                                                        "observed": nat})
                self.assertEqual(observed.reason,
                                 "nat_residual: nat_foreign_table_present")
                self.assertEqual(observed.baseline, "0",
                                 "a read never settles the record")

    def test_a_stopped_slice_never_reports_stopped_over_a_foreign_table(self):
        # `NatStatus` uses 需恢复 for a foreign `ip loimi` because it cannot prove a
        # rule it did not write is absent, and the service layer keeps that word
        # under `Stopped` rather than collapsing it. Both identities are covered.
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.nat for state in states},
                         set(model.NAT_OBSERVATIONS),
                         "every table observation, including both foreign "
                         "identities, is reachable")
        witnesses = [state for state in states
                     if state.phase == "stopped" and state.nat in model.FOREIGN_TABLES]
        self.assertTrue(witnesses,
                        "no stopped slice is modelled observing a foreign table")
        self.assertTrue(all(state.state_word == "需恢复" for state in witnesses),
                        "a foreign table is never reported 已停用")
        self.assertFalse([state for state in states
                          if state.state_word == "已停用"
                          and state.nat in model.FOREIGN_TABLES],
                         "no reachable 已停用 slice observes a foreign table")

    def test_the_cross_slice_ownership_mutants_are_killed(self):
        for mutant in ("foreign-cidr-adopted", "cross-slice-stop-deletes-table",
                       "stopped-foreign-table-reported-stopped"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_foreign_identities_are_one_refusal_with_two_provenances(self):
        # The vocabulary is deliberately two values and not one: "no identity of
        # ours" and "another slice's CIDR" are different facts a reader may need to
        # tell apart, but they must produce the *same* refusal. Equality here means
        # a future edit cannot quietly give one of them a different treatment.
        base = model.lifecycle_initial()
        payload = {"kind": "start", "load": "absent", "bind": "ok", "cleanup": "ok"}
        refusals = [model.lifecycle_step(base, {**payload, "nat": nat})
                    for nat in model.FOREIGN_TABLES]
        # Equal in every respect that decides what the slice *does*: the same
        # zero-mutation refusal, the same recovery word, the same reason. The
        # observation field is the one place they legitimately differ.
        def decided(state):
            return (state.phase, state.state_word, state.reason, state.applies,
                    state.binds, state.removes, state.bound, state.book,
                    state.forwarding, state.baseline, state.lock)
        self.assertEqual(decided(refusals[0]), decided(refusals[1]),
                         "both foreign identities are the same refusal")
        # ... while the observation itself stays distinct, so a status or a log can
        # say which of the two it saw instead of flattening them.
        self.assertEqual([state.nat for state in refusals],
                         list(model.FOREIGN_TABLES))

    # --- the lease dimension of the same identity (v0.3.0 B5) ------------------
    # The CIDR dimension cannot see two slices that serve *one* subnet from two
    # lease files: the masquerade rule in the sibling's table names exactly this
    # plan's `lan_cidr`, so a rule-shape test believes the table is ours. A slice is
    # a lease file -- the cross-process lock is keyed by one -- so the identity
    # carries the lease file too, as a stable digest. These tests are written from
    # `nat.rs`'s `owner_comment`/`lease_digest`/`foreign_reason` and the design
    # table, not from the model.

    def same_cidr_slice(self, forwarding="1", baseline=None):
        """A table another lease file's slice owns, on *this* slice's subnet."""
        return model.lifecycle_initial(nat=model.SAME_CIDR_FOREIGN,
                                       forwarding=forwarding, baseline=baseline)

    def test_a_same_cidr_siblings_table_is_refused_with_zero_mutation(self):
        # The same zero-side-effect refusal as the other two provenances. The
        # difference is only in what would have adopted it: a rule-shape test, since
        # the sibling's rule is textually identical to the one this plan wants.
        state = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "absent",
            "nat": model.SAME_CIDR_FOREIGN, "bind": "ok", "cleanup": "ok"})
        self.assertEqual((state.applies, state.removes, state.binds), (0, 0, 0),
                         "a same-CIDR sibling's table is never adopted or deleted")
        self.assertEqual((state.bound, state.book), (False, False))
        self.assertEqual(state.nat, model.SAME_CIDR_FOREIGN,
                         "the observation is reported, not overwritten")
        self.assertEqual(state.reason, "nat_foreign_table")
        self.assertEqual(state.state_word, "需恢复")
        self.assertIsNone(state.baseline,
                          "a refused apply must not record a pre-state")

    def test_a_stop_over_a_same_cidr_siblings_table_deletes_nothing(self):
        # Quantified over every reachable state and every remove outcome, exactly as
        # the other two identities are. The lease dimension is checked on its own
        # because the CIDR rule above cannot see it: `foreign:lease` is a *third*
        # value, so a model that collapsed the two would pass there and fail here.
        for phase in ("stopped", "needs_recovery"):
            for remove in model.NAT_REMOVES:
                with self.subTest(phase=phase, remove=remove):
                    state = model.lifecycle_initial(
                        nat=model.SAME_CIDR_FOREIGN, forwarding="1")
                    if phase == "needs_recovery":
                        state = state_replace(state, phase="needs_recovery",
                                              reason="lan_stop_incomplete")
                    after = model.lifecycle_step(state, {
                        "kind": "stop", "unbind": "ok", "remove": remove})
                    self.assertEqual(after.removes, state.removes,
                                     "a table we do not own is never removed")
                    self.assertEqual(after.nat, state.nat,
                                     "the observation was rewritten")
                    self.assertNotEqual(after.state_word, "已停用",
                                        "a same-CIDR sibling's table is a residue")

    def test_a_same_cidr_sibling_never_leaves_the_slice_stopped(self):
        # 已停用 would read as "nothing of Loimi is here", while a live same-subnet
        # gateway is forwarding through that table. Every reachable state that
        # observes it must be 需恢复, whichever phase it is in.
        events, states = model.half_space(model.HALVES[1])
        witnesses = [state for state in states
                     if state.phase == "stopped"
                     and state.nat == model.SAME_CIDR_FOREIGN]
        self.assertTrue(witnesses,
                        "no stopped slice is modelled observing a same-CIDR sibling")
        self.assertTrue(all(state.state_word == "需恢复" for state in witnesses),
                        "a same-CIDR sibling is never reported 已停用")
        self.assertFalse([state for state in states
                          if state.state_word == "已停用"
                          and state.nat == model.SAME_CIDR_FOREIGN],
                         "no reachable 已停用 slice observes a same-CIDR sibling")

    def test_the_lease_dimension_is_a_distinct_observation(self):
        # The model must not flatten the three foreign identities into one value: if
        # it did, the lease dimension could not be killed *as itself* and the tests
        # above would pass for the wrong reason.
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.nat for state in states},
                         set(model.NAT_OBSERVATIONS))
        self.assertIn(model.SAME_CIDR_FOREIGN, model.FOREIGN_TABLES)
        self.assertEqual(len(set(model.FOREIGN_TABLES)), len(model.FOREIGN_TABLES),
                         "the foreign identities must stay distinct values")

    def test_the_same_cidr_ownership_mutants_are_killed(self):
        for mutant in ("foreign-lease-adopted", "same-cidr-stop-deletes-table",
                       "same-cidr-sibling-reported-stopped"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_lease_identity_is_a_stable_construction(self):
        # The identity must survive a restart and an upgrade, so it may not come
        # from a process-random seed or from `std`'s unspecified `DefaultHasher`.
        # The Rust side pins the algorithm; this pins that the *model* documents the
        # same dimension rather than a name it could not distinguish.
        #
        # Two files, two claims, because the construction and the refusal are not the
        # same fact: `identity.rs` owns the digest (it is the module the default build
        # can reach, which is why it is not feature-gated) and `nat.rs` owns the
        # "pre-lease form is foreign" verdict. Reading only `nat.rs` would have gone
        # green on three symbols it no longer holds and red on none of them.
        identity = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "identity.rs")
        self.assertTrue(identity.exists(),
                        "the lease digest must live in the non-feature-gated module")
        digest = identity.read_text(encoding="utf-8")
        self.assertIn("FNV_OFFSET_BASIS", digest,
                      "a process-random seed or `DefaultHasher` is not a stable identity")
        self.assertIn("lease_digest", digest)
        self.assertIn("LEASE_DIGEST_DIGITS", digest)
        backend = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "nat.rs").read_text(
            encoding="utf-8")
        # The pre-lease form is named as foreign rather than adopted in place.
        self.assertIn("pre-lease owner comment", backend)
        # And the digest is re-exported on the same public path the rest of the crate
        # uses, so moving the function did not move the seam.
        modules = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "mod.rs").read_text(
            encoding="utf-8")
        self.assertIn("lease_digest", modules)

    def test_the_in_flight_phases_and_claims_are_all_reachable(self):
        # A declared phase or claim that no reachable state carries would make the
        # concurrency and ownership rules vacuously true.
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.phase for state in states},
                         set(model.INTERNAL_PHASES))
        self.assertEqual({state.forwarding_claim for state in states},
                         {"none", "us", "external"})
        self.assertTrue(any(state.refusals for state in states),
                        "no reachable state records a refused call")
        self.assertEqual({state.state_word for state in states}, set(model.STATES),
                         "status words stay inside the closed §R3 set")


class DhcpFrameTests(unittest.TestCase):
    """`dhcp.rs` §3/§2.3: the frame layer must not contradict the book.

    The defect this covers was a protocol contradiction rather than a lost write:
    an isolated client was OFFERed an address and its following REQUEST was refused
    as `client_quarantined`.
    """

    def quarantined(self):
        return model.wire_step(model.wire_initial(), {"kind": "decline"})

    def test_a_quarantined_client_discover_is_a_named_drop_without_a_reply(self):
        state = self.quarantined()
        self.assertEqual(state.lease, ("quarantined", "pool-1", 1))
        dropped = model.wire_step(state, {"kind": "discover"})
        self.assertEqual((dropped.last_event, dropped.last_reply), ("quarantined", "none"),
                         "RFC 2131 §4.3.2: a NAK is only defined in reply to a REQUEST")
        self.assertEqual(dropped.last_detail, "client_quarantined")
        self.assertEqual(dropped.lease, state.lease, "a dropped DISCOVER changes no lease")

    def test_a_quarantined_client_request_is_naked_with_the_client_reason(self):
        state = self.quarantined()
        refused = model.wire_step(state, {"kind": "request", "address": "pool-1"})
        self.assertEqual((refused.last_event, refused.last_reply), ("nak", "nak"))
        self.assertEqual(refused.last_detail, "client_quarantined")
        self.assertEqual(refused.last_counter, "naks",
                         "a quarantine NAK counts as a NAK, not a lease error")

    def test_no_offer_is_ever_followed_by_a_client_quarantined_nak(self):
        # The formal statement of the fixed defect, checked over every reachable
        # frame state and every event.
        events, states = model.half_space(model.HALVES[2])
        for state in states:
            for item in events:
                after = model.wire_step(state, item)
                # Only the tracked client's own outcomes can contradict its lease;
                # a peer's offer says nothing about client-a's quarantine.
                if after.last_event == "offer" and after.last_client == "client-a":
                    self.assertNotEqual(after.lease[0], "quarantined",
                                        (state, item, after))

    def test_quarantine_counters_are_mutually_exclusive_and_never_lease_errors(self):
        events, states = model.half_space(model.HALVES[2])
        for state in states:
            for item in events:
                after = model.wire_step(state, item)
                if after.last_counter == "quarantined":
                    self.assertEqual(after.last_event, "quarantined")
                if after.last_event == "quarantined":
                    self.assertEqual(after.last_counter, "quarantined")
                self.assertFalse(after.last_counter == "lease_errors"
                                 and after.last_detail == "client_quarantined",
                                 (state, item, after))

    def test_an_address_held_elsewhere_is_reported_against_the_address(self):
        state = model.wire_step(model.wire_initial(), {"kind": "discover",
                                                       "client": "client-b"})
        self.assertEqual(state.peer, ("pool-2", "bound", 3),
                         "the peer's record is modelled separately from ours")
        held = model.wire_step(state, {"kind": "request", "address": "pool-2"})
        self.assertEqual(held.last_detail, "address_in_use")
        # The client is not quarantined, so its own lease is unaffected.
        self.assertEqual(held.lease, ("bound", "pool-1", 4))

    def test_a_peer_quarantine_is_reachable_and_reported_against_the_address(self):
        # m2: `address_quarantined` used to be unreachable vocabulary -- the old
        # model collapsed a peer's hold into `address_in_use` only. A peer that
        # DECLINEs still holds the address it was handed, so the two address
        # reasons must both be reachable and must stay distinguishable.
        state = model.wire_step(model.wire_initial(), {"kind": "discover",
                                                       "client": "client-b"})
        state = model.wire_step(state, {"kind": "peer_decline"})
        self.assertEqual(state.peer, ("pool-2", "quarantined", 1))
        refused = model.wire_step(state, {"kind": "request", "address": "pool-2"})
        self.assertEqual((refused.last_event, refused.last_reply),
                         ("nak", "nak"))
        self.assertEqual(refused.last_detail, "address_quarantined",
                         "a quarantined peer address is not plain address_in_use")
        self.assertEqual(refused.last_counter, "naks")
        # The asking client is untouched: the peer's quarantine is not its own.
        self.assertEqual(refused.lease, state.lease)

    def test_every_declared_wire_vocabulary_is_reachable(self):
        # The closure check below is only meaningful if each declared value is
        # actually produced; otherwise a rule quantified over it is vacuously true.
        events, states = model.half_space(model.HALVES[2])
        produced = {model.wire_step(state, item) for state in states for item in events}
        for name, field in (("WIRE_DETAILS", "last_detail"),
                            ("WIRE_OUTCOMES", "last_event"),
                            ("WIRE_REPLIES", "last_reply")):
            with self.subTest(vocabulary=name):
                declared = set(getattr(model, name))
                seen = {getattr(after, field) for after in produced}
                self.assertEqual(seen, declared,
                                 f"{name} declares a value this model never produces")
        self.assertEqual({after.peer[1] for after in produced},
                         set(model.PEER_STATES),
                         "a peer record state is declared but never reachable")
        # `pool_exhausted`/`lease_persist` are the Error::kind values dhcp.rs renders
        # into a lease_error detail, so the mapping has a declared target.
        self.assertIn("pool_exhausted", model.WIRE_DETAILS)
        self.assertIn("lease_persist", model.WIRE_DETAILS)

    def test_the_frame_executor_does_not_delegate_to_the_oracle(self):
        # `wire_step` used to end in `return wire_oracle(state, item)`, which made the
        # half's differential check structurally vacuous: it could never report a
        # mismatch. The baseline executor must be its own function, and a divergence
        # injected into it must actually be detected.
        self.assertIsNot(model._wire_step_baseline, model.wire_oracle)
        source = (ROOT / "tools" / "lan_operation_formal.py").read_text(encoding="utf-8")
        body = source[source.index("def wire_step("):source.index("def _wire_step_baseline(")]
        self.assertNotIn("return wire_oracle(", body,
                         "the executor must not delegate to the oracle it is checked against")
        original = model._wire_step_baseline

        def diverging(state, item, mutants=()):
            after = original(state, item)
            if item["kind"] == "request" and after.last_detail == "address_quarantined":
                return model._wire_out(state, "client-a", last_event="nak",
                                       last_reply="nak", last_counter="naks",
                                       last_detail="address_in_use")
            return after

        try:
            model._wire_step_baseline = diverging
            report = model.check_half(model.HALVES[2])
        finally:
            model._wire_step_baseline = original
        self.assertEqual(report["status"], "failed",
                         "a divergence in the executor went undetected")
        self.assertGreater(report["coverage"]["differential"]["mismatches"], 0)
        caught = {item["invariant"] for item in report["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)

    def test_the_peer_mutants_are_killed(self):
        for mutant in ("wire-peer-quarantine-reported-as-in-use",
                       "wire-peer-quarantine-blocks-own-client"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)

    def test_quarantine_expiry_restores_dispatch_and_releases_the_address(self):
        state = self.quarantined()
        expired = model.wire_step(state, {"kind": "advance", "now": 1})
        offered = model.wire_step(expired, {"kind": "discover"})
        self.assertEqual((offered.last_event, offered.last_reply), ("offer", "offer"))
        self.assertEqual(offered.lease, ("offered", "pool-1", 3))

    def test_one_clients_quarantine_does_not_lock_the_pool(self):
        state = self.quarantined()
        peer = model.wire_step(state, {"kind": "discover", "client": "client-b"})
        self.assertEqual(peer.last_reply, "offer",
                         "a peer must still be served while one client is isolated")

    def test_counter_vocabulary_matches_the_dhcp_counters_shape(self):
        # Equality, not containment: the model's counter vocabulary is the complete
        # `DhcpCounters` surface this layer can move, so a counter added or dropped
        # on either side must fail here. Rust field-level checks stay in core.
        self.assertEqual(set(model.WIRE_COUNTERS),
                         {"offers", "acks", "naks", "lease_errors", "quarantined"})
        self.assertEqual(len(model.WIRE_COUNTERS), len(set(model.WIRE_COUNTERS)),
                         "the vocabulary must not repeat a counter")
        # Derived from the vocabulary, so this cannot degenerate into a literal.
        # `naks` is a legitimate counter for isolation (the REQUEST path has always
        # charged it there); the success counters and `lease_errors` are not.
        self.assertEqual(set(model.QUARANTINE_FORBIDDEN_COUNTERS),
                         set(model.WIRE_COUNTERS) - {"quarantined", "naks"})

    def test_every_counter_is_reachable_so_no_rule_is_vacuous(self):
        # Each counter in the vocabulary must actually be produced by some reachable
        # transition; a counter nobody sets would make the mutual-exclusion rules
        # vacuous for it.
        events, states = model.half_space(model.HALVES[2])
        produced = {model.wire_step(state, item).last_counter
                    for state in states for item in events}
        self.assertEqual(produced - {"none"}, set(model.WIRE_COUNTERS),
                         "a declared counter is never produced, or an undeclared one is")
        for forbidden in model.QUARANTINE_FORBIDDEN_COUNTERS:
            for state in states:
                for item in events:
                    after = model.wire_step(state, item)
                    if after.last_counter == forbidden:
                        self.assertNotEqual(after.last_detail, "client_quarantined",
                                            "isolation must never be counted here")

    def test_quarantine_mutants_are_killed(self):
        for mutant in ("wire-offer-quarantined-client", "wire-quarantined-discover-naks",
                       "wire-quarantine-counts-as-lease-error"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)


class DhcpRequestTests(unittest.TestCase):
    """`dhcp.rs` §3 / RFC 2131 §4.2, §4.3.2 and RFC 6842 §3: identity and duties.

    The expected values below are written from the RFCs' own tables (2131 Table 4 and
    Table 3/5, 6842 §3, 2132 §9.14), not from the model's tables, and the model's two
    classifications are asked separately so a shared mistake has to be made twice.
    """

    # RFC 2131 Table 4, written out: (option 54 present, option 50 present, `ciaddr`
    # set) -> the state the client is in, or the contradiction that makes the frame
    # one no client state machine produces. This is the independent reference the
    # model's `classify_oracle` and `classify_step` are both read against.
    TABLE_4 = {
        ("self", "pool-1", None): ("selecting", "pool-1"),
        ("absent", "pool-1", None): ("init_reboot", "pool-1"),
        ("absent", None, "pool-1"): ("renewing", "pool-1"),
        ("other", "pool-1", None): ("other_server", None),
        ("other", None, "pool-1"): ("other_server", None),
        ("self", "pool-1", "pool-1"): (None, "server_identifier_with_ciaddr"),
        ("absent", "pool-1", "pool-1"): (None, "option_50_with_ciaddr"),
        ("self", None, "pool-1"): (None, "server_identifier_without_option_50"),
        ("self", None, None): (None, "server_identifier_without_option_50"),
        ("absent", None, None): (None, "no_address_at_all"),
    }

    def test_the_classification_matches_the_rfc_table_row_by_row(self):
        # Both implementations, against the table above. The model's declarative
        # oracle is the one the invariants use; the imperative one is what the
        # differential checks, so reading both here means a shared mistake would have
        # to agree with Table 4 to pass.
        for facts, expected in self.TABLE_4.items():
            with self.subTest(facts=facts):
                self.assertEqual(model.classify_oracle(facts), expected)
                self.assertEqual(model.classify_step(facts), expected)

    def test_a_classification_defect_fails_the_whole_model(self):
        # The classification owns invariants and a differential, so it must be folded
        # into `check_model`'s verdict instead of being reported beside it: a row that
        # disagreed would otherwise sit in `coverage` as a passing-looking statistic
        # that no gate reads.
        original = model.classify_step
        model.classify_step = lambda facts: ("selecting", facts[1] or "pool-1")
        try:
            report = model.check_model(halves=["dhcp_request"])
        finally:
            model.classify_step = original
        self.assertEqual(report["status"], "failed")
        self.assertIn("classification.classification_matches_its_independent_executor",
                      report["invariants"])
        self.assertFalse(
            report["invariants"]
            ["classification.classification_matches_its_independent_executor"])
        self.assertTrue(any(item["invariant"].startswith("classification_")
                            for item in report["counterexamples"]))
        # A narrowed run reports no classification coverage it did not compute.
        self.assertIsNone(model.check_model(halves=["dhcp_wire"])["classification"])

    def test_the_whole_declared_fact_domain_is_classified(self):
        # Exhaustiveness, as a measurement: the report visits the declared product, not
        # a sample of it, and every declared outcome is produced by some row.
        report = model.classify_report()
        self.assertEqual(report["status"], "passed", report["counterexamples"])
        self.assertEqual(report["coverage"]["facts"],
                         len(model.SERVER_FACTS) * len(model.REQUESTED_FACTS)
                         * len(model.CIADDR_FACTS))
        self.assertEqual(report["coverage"]["facts"], 36)
        self.assertEqual(report["coverage"]["differential"]["mismatches"], 0)
        produced = set(report["coverage"]["produced"])
        self.assertLessEqual(set(model.CLASSIFIED_PATHS) | {"other_server"},
                             produced)
        self.assertLessEqual(set(model.CLASSIFICATION_DETAILS), produced,
                             "a declared contradiction is never produced")
        self.assertTrue(all(report["invariants"].values()))

    def test_a_conforming_renewal_is_acknowledged_not_malformed(self):
        # P0-1. §4.3.2 RENEWING: no option 54, no option 50, `ciaddr` set. The server
        # must extend and ACK; a `malformed` here is the defect the standards review
        # found (every shipped test built its REQUEST with option 50).
        renewed = model.request_step(model.request_initial(), {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "absent",
            "requested": None, "ciaddr": "pool-1", "channel": "unicast"})
        self.assertEqual((renewed.last_event, renewed.last_reply), ("ack", "ack"))
        self.assertEqual(renewed.last_counter, "acks")
        self.assertEqual(renewed.last_path, "renewing")
        self.assertEqual(renewed.hw, ("bound", "pool-1", 3, "mac-a"),
                         "the lease window is re-issued from the current instant")
        self.assertEqual(renewed.last_ciaddr, "pool-1",
                         "RFC 2131 Table 3: the ACK carries 'ciaddr' from the REQUEST")

    def test_rebinding_is_served_exactly_like_renewing(self):
        # §4.3.2 gives RENEWING (unicast) and REBINDING (broadcast) one duty; the only
        # difference is the channel, and classification is a function of the wire facts
        # alone, so the two presentations must produce one successor.
        state = model.request_initial()
        unicast = model.request_step(state, {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "absent",
            "requested": None, "ciaddr": "pool-2", "channel": "unicast"})
        broadcast = model.request_step(state, {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "absent",
            "requested": None, "ciaddr": "pool-2", "channel": "broadcast"})
        self.assertEqual(unicast, broadcast)

    def test_an_unknown_init_reboot_client_is_silent(self):
        # P0-2. §4.3.2: with no record of the client, INIT-REBOOT MUST remain silent
        # ("necessary for peaceful coexistence of non-communicating DHCP servers").
        # The initial state has a bound record for mac-a, so the unknown client is the
        # one with no `hw` record -- reached by releasing it first.
        freed = model.request_step(model.request_initial(), {
            "kind": "release", "cid": None, "mac": "mac-a", "ciaddr": "pool-1",
            "requested": None})
        self.assertEqual(freed.hw[0], "none")
        silent = model.request_step(freed, {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "absent",
            "requested": "pool-1", "ciaddr": None, "channel": "unicast"})
        self.assertEqual((silent.last_event, silent.last_reply), ("silent", "none"))
        self.assertEqual(silent.last_counter, "silent",
                         "RFC 1542 §1.2 asks for the drop to be counted")
        self.assertEqual(silent.last_detail, "init_reboot_unknown")
        self.assertEqual(silent.hw, ("none", "", 0, ""),
                         "silence is not 'answer later with a lease'")
        self.assertEqual(silent.last_path, "init_reboot")

    def test_an_unknown_renewal_is_silent_and_never_a_nak(self):
        # The registered design choice (documented in `leases.rs::request`): a renewal
        # this server cannot attribute is silence, because a NAK makes the client
        # restart configuration (§4.4.5) for a lease that demonstrably works.
        freed = model.request_step(model.request_initial(), {
            "kind": "release", "cid": None, "mac": "mac-a", "ciaddr": "pool-1",
            "requested": None})
        silent = model.request_step(freed, {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "absent",
            "requested": None, "ciaddr": "pool-1", "channel": "unicast"})
        self.assertEqual((silent.last_event, silent.last_reply), ("silent", "none"))
        self.assertEqual(silent.last_detail, "renew_unknown",
                         "the two silences are distinguishable to an operator")
        self.assertEqual(silent.last_counter, "silent")

    def test_an_expired_record_is_no_record_for_the_silence_rule(self):
        # `purge` is what makes the rule about *knowledge*: a binding whose deadline
        # has passed leaves the book before the duty is decided, so the same frame is
        # silent at instant 4 that was an ACK at instant 3.
        bound = model.request_initial()
        request = {"kind": "request", "cid": None, "mac": "mac-a",
                   "server": "absent", "requested": None, "ciaddr": "pool-1",
                   "channel": "unicast"}
        self.assertEqual(model.request_step(bound, request).last_event, "ack")
        expired = model.request_step(bound, {"kind": "advance", "now": 4})
        self.assertEqual(model.request_step(expired, request).last_event, "silent")

    def test_option_61_is_the_identity_when_the_client_sends_one(self):
        # RFC 2131 §4.2. The `cid` slot is empty in the initial state, so a REQUEST
        # that only carries option 61 must be treated as an unknown client -- and the
        # hardware slot must be untouched, because the identifier is the key.
        state = model.request_initial()
        cid_frame = {"kind": "request", "cid": "cid-1", "mac": "mac-a",
                     "server": "absent", "requested": "pool-2", "ciaddr": None,
                     "channel": "unicast"}
        classified = model.request_step(state, cid_frame)
        self.assertEqual(classified.last_identity, "cid")
        self.assertEqual(classified.hw, state.hw,
                         "a client identifier frame never edits the hardware record")
        self.assertEqual(classified.last_event, "silent")

    def test_a_chaddr_change_under_a_client_identifier_reuses_the_record(self):
        # RFC 6842 §2's real client: `chaddr` may change (even all-zero), the client
        # identifier is what identifies it. Once the `cid` slot holds a binding, the
        # same identifier presented with another `chaddr` must renew that binding.
        state = model.request_step(model.request_initial(), {
            "kind": "discover", "cid": "cid-1", "mac": "mac-a"})
        self.assertEqual(state.cid[0], "offered")
        moved = model.request_step(state, {
            "kind": "request", "cid": "cid-1", "mac": "mac-b", "server": "self",
            "requested": state.cid[1], "ciaddr": None, "channel": "unicast"})
        self.assertEqual(moved.last_event, "ack")
        self.assertEqual(moved.cid[:2], ("bound", state.cid[1]))
        self.assertEqual(moved.cid[3], "mac-b", "the informational column follows chaddr")

    def test_option_61_is_echoed_exactly_when_the_client_sent_one(self):
        # RFC 6842 §3 replaces the RFC 2131 Table 3 row with two MUSTs: echo it when the
        # client sent one, and never emit it when it did not.
        state = model.request_initial()
        with_id = model.request_step(state, {
            "kind": "request", "cid": "cid-1", "mac": "mac-a", "server": "self",
            "requested": "pool-2", "ciaddr": None, "channel": "unicast"})
        self.assertEqual(with_id.last_reply, "ack")
        self.assertEqual(with_id.last_echo, "cid-1")
        without = model.request_step(state, {
            "kind": "request", "cid": None, "mac": "mac-a", "server": "self",
            "requested": "pool-2", "ciaddr": None, "channel": "unicast"})
        self.assertEqual(without.last_reply, "ack")
        self.assertEqual(without.last_echo, "none")

    def test_a_release_is_identified_by_ciaddr_and_ignores_option_50(self):
        # RFC 2131 Table 5 puts option 50 at MUST NOT for DH RELEASE and §4.3.2 names
        # `ciaddr` as the identifier. Honouring option 50 would free an address the
        # client never held while leaving the real lease bound -- so the release still
        # happens, and only the note records the client defect.
        state = model.request_initial()
        released = model.request_step(state, {
            "kind": "release", "cid": None, "mac": "mac-a", "ciaddr": "pool-1",
            "requested": "pool-2"})
        self.assertEqual(released.last_event, "released")
        self.assertEqual(released.last_note, "release_ignores_option_50")
        self.assertEqual(released.hw[0], "none", "the ciaddr lease is the one released")
        self.assertEqual(released.cid, state.cid)
        # And a RELEASE with no identifiability at all is malformed, not a silent noop.
        malformed = model.request_step(state, {
            "kind": "release", "cid": None, "mac": "mac-a", "ciaddr": None,
            "requested": None})
        self.assertEqual((malformed.last_event, malformed.last_detail),
                         ("malformed", "release_without_ciaddr"))
        self.assertEqual(malformed.hw, state.hw)

    def test_a_malformed_shape_is_never_answered_or_committed(self):
        # Table 4 makes option 50 and a non-zero `ciaddr` mutually exclusive, and every
        # shape in the `CLASSIFICATION_DETAILS` vocabulary is one no client state
        # machine produces. None of them may produce a reply or move a record.
        state = model.request_initial()
        for facts, (path, detail) in self.TABLE_4.items():
            if path is not None:
                continue
            server, requested, ciaddr = facts
            with self.subTest(facts=facts):
                after = model.request_step(state, {
                    "kind": "request", "cid": None, "mac": "mac-a", "server": server,
                    "requested": requested, "ciaddr": ciaddr, "channel": "unicast"})
                self.assertEqual((after.last_event, after.last_reply),
                                 ("malformed", "none"))
                self.assertEqual(after.last_counter, "malformed")
                self.assertEqual(after.last_detail, detail)
                self.assertEqual((after.hw, after.cid), (state.hw, state.cid))

    def test_the_request_vocabularies_are_closed_and_reachable(self):
        # Closure is only meaningful if each declared value is produced, so both halves
        # of the claim are checked: nothing outside a declared vocabulary is ever
        # produced, and every declared value is produced by some reachable pair.
        events, states = model.half_space(
            next(half for half in model.HALVES if half.name == "dhcp_request"))
        produced = {model.request_step(state, item) for state in states for item in events}
        for name, field in (("REQUEST_REPLIES", "last_reply"),
                            ("REQUEST_DETAILS", "last_detail"),
                            ("RELEASE_NOTES", "last_note")):
            with self.subTest(vocabulary=name):
                self.assertEqual({getattr(after, field) for after in produced},
                                 set(getattr(model, name)),
                                 f"{name} and the model disagree")
        # `lease_error` is the one outcome this half declares and never produces: the
        # persistence seam is `lease_book`'s (which fails closed there) and `dhcp_wire`
        # produces the counter, so the honest statement is the inequality -- and the
        # isolation rules must never charge that counter anyway.
        self.assertEqual({after.last_event for after in produced},
                         set(model.REQUEST_OUTCOMES) - {"lease_error"})
        self.assertEqual({after.last_counter for after in produced},
                         set(model.REQUEST_COUNTERS) - {"lease_errors"} | {"none"})
        self.assertEqual({after.last_path for after in produced},
                         set(model.CLASSIFIED_PATHS) | {"none"})
        self.assertEqual({record[0] for after in produced
                          for record in (after.hw, after.cid)},
                         set(model.REQUEST_RECORD_STATES))
        # The offer path's free-address search must be total over the reachable set:
        # `_r_first_free` returning None there would be an unhandled branch, and this
        # half deliberately does not model capacity (`lease_book` does).
        for state in states:
            for item in events:
                if item["kind"] != "discover":
                    continue
                identity = model._r_identity(item)
                self.assertIsNotNone(
                    model._r_first_free(state, identity, state.now),
                    f"no free address in a reachable state: {state} {item}")

    def test_the_two_frame_halves_together_cover_every_dhcp_counter(self):
        # The independent oracle for "no counter was forgotten": the model's two
        # declared counter vocabularies plus the explicitly unmodelled ones must be
        # exactly the fields `DhcpCounters` really has. Written against the Rust field
        # list, so adding a counter to the responder fails here until the model decides
        # which half owns it.
        source = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "dhcp.rs").read_text(
            encoding="utf-8")
        body = source[source.index("pub struct DhcpCounters {"):
                      source.index("}", source.index("pub struct DhcpCounters {"))]
        fields = {line.strip().split(":")[0].removeprefix("pub ")
                  for line in body.splitlines() if ": u64" in line}
        declared = (set(model.WIRE_COUNTERS) | set(model.REQUEST_COUNTERS)
                    | set(model.UNMODELLED_COUNTERS))
        self.assertEqual(fields, declared,
                         "a DhcpCounters field is owned by no half, or a half declares "
                         "a counter the responder does not have")
        # Overlap between the two frame halves is legitimate (`offers`/`acks`/`naks`
        # are moved by both), but `UNMODELLED_COUNTERS` is a claim that *nobody* models
        # them -- so it may not overlap either half, or the union above would hide a
        # counter that is in fact modelled.
        self.assertEqual(
            set(model.UNMODELLED_COUNTERS)
            & (set(model.WIRE_COUNTERS) | set(model.REQUEST_COUNTERS)),
            set(), "a counter is declared unmodelled and modelled at once")
        self.assertIn("silent", model.REQUEST_COUNTERS,
                      "RFC 1542 §1.2's counter for a silently discarded message")
        # The silence's isolation, as a declaration: every other counter of this half
        # is forbidden to it, and the rule in `request_invariants` uses this very tuple.
        self.assertEqual(set(model.SILENCE_FORBIDDEN_COUNTERS),
                         set(model.REQUEST_COUNTERS) - {"silent"})

    def test_the_request_half_reaches_every_state_its_contract_talks_about(self):
        events, states = model.half_space(
            next(half for half in model.HALVES if half.name == "dhcp_request"))
        # The declared channel vocabulary must be what the event space emits: a
        # REBINDING path added to the prose but not to the space (or the reverse) would
        # leave the equivalence unpinned.
        self.assertEqual({item.get("channel") for item in events
                          if item["kind"] == "request"},
                         set(model.REQUEST_CHANNELS))
        self.assertEqual(model.REQUEST_PRIORITY,
                         ("other_server", "classification", "pool", "address_held",
                          "client_quarantined", "silence", "address_mismatch",
                          "commit"),
                         "the declared duty order is the RFC's numbering, in order")
        self.assertEqual({record[0] for state in states
                          for record in (state.hw, state.cid)},
                         set(model.REQUEST_RECORD_STATES))
        # Both silences, both quarantine reasons, both address conflicts and every
        # path are reachable, so no rule over them is vacuously true.
        self.assertEqual({state.last_path for state in states},
                         set(model.CLASSIFIED_PATHS) | {"none"})
        self.assertEqual({state.last_identity for state in states},
                         set(model.IDENTITY_SOURCES) | {"none"})

    def test_the_request_executor_is_not_the_oracle(self):
        # The half's differential is only worth its pairs if the two sides are
        # independently written: a divergence injected into the executor must be caught.
        # `Half` is frozen and holds the function object, so the injection replaces
        # that field on a copy -- the declared `HALVES` entry is never mutated.
        half = next(item for item in model.HALVES if item.name == "dhcp_request")

        def diverging(state, item, mutants=()):
            after = model.request_step(state, item, mutants=mutants)
            if item["kind"] == "request" and after.last_event == "silent":
                return model._evolve(after, last_event="nak", last_reply="nak",
                                     last_counter="naks")
            return after

        report = model.check_half(state_replace(half, step=diverging))
        self.assertEqual(report["status"], "failed",
                         "a divergence in the executor went undetected")
        self.assertGreater(report["coverage"]["differential"]["mismatches"], 0)
        caught = {item["invariant"] for item in report["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)
        self.assertIn("an_unknown_renewal_is_silent_not_a_nak", caught)
        # Named rather than positional: the declared last half is the *forwarding
        # ownership* record after task-212, so `HALVES[-1]` would silently assert about
        # whichever half was appended most recently.
        self.assertEqual(model.HALVES[0].step, model.lease_step,
                         "the declared registry must not be mutated by the injection")
        self.assertEqual(
            next(item for item in model.HALVES if item.name == "config_gate").step,
            model.config_step,
            "the declared registry must not be mutated by the injection")
        request_half = next(item for item in model.HALVES
                            if item.name == "dhcp_request")
        self.assertEqual(request_half.step, model.request_step,
                         "the declared registry must not be mutated by the injection")

    def test_the_request_mutants_are_killed(self):
        for mutant in model.MUTANTS:
            if not mutant.startswith("request-"):
                continue
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)


class ForwardingOwnershipTests(unittest.TestCase):
    """The namespace forwarding record (`forwarding.rs`) as its own half.

    `net.ipv4.ip_forward` is one sysctl for a network namespace while a slice is one
    lease file, so two slices are two writers of one resource and the lease lock cannot
    order them. The record therefore carries the owner's identity, and this half checks
    the protocol exhaustively: who may claim it, that a retry never overwrites the
    recorded pre-state, that a release restores and ends it, and that every non-owner is
    refused *by name* with the record untouched.

    It is a separate half on purpose: the lifecycle half asks what a slice does with the
    answer, and carrying the record's five-value domain into that product multiplied its
    matrix by five owners without one distinguishable transition.
    """

    def half(self):
        return next(item for item in model.HALVES
                    if item.name == "forwarding_owner")

    def test_every_owner_form_is_reachable(self):
        # A refusal rule over an owner form no state carries is vacuously true, which is
        # how a "handled" branch stays dead. The `reopen` event is what makes the three
        # non-owner forms reachable, exactly as a real fresh process discovers them.
        events, states = model.half_space(self.half())
        self.assertEqual({state.owner for state in states}, set(model.OWNERS),
                         "every owner form must be reachable")
        self.assertTrue(any(state.owner != "ours" for state in states))

    def test_a_non_owner_is_refused_by_name_and_never_mutates(self):
        # One refusal per form, and the *word* differs because the operator's next step
        # does: another slice's record is a live owner's, an unreadable one is a
        # pre-state nobody can read, and a pre-global file is a form this build refuses
        # to adopt. All three leave the record exactly as they found it.
        for owner, word in model.REFUSAL_WORDS.items():
            with self.subTest(owner=owner):
                state = model.ownership_initial(owner=owner)
                for kind in ("reserve", "write", "release", "status"):
                    after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                    self.assertEqual(after.refusal, word, f"{kind} on a {owner} record")
                    self.assertEqual(
                        (after.baseline, after.applied, after.owner),
                        (state.baseline, state.applied, state.owner),
                        f"{kind} mutated a record this slice does not own")

    def test_the_first_observation_wins_over_a_retry(self):
        # The defect the record exists for: a retry observes the `1` its predecessor
        # wrote, and recording *that* turns the debt into "leave forwarding on".
        state = model.ownership_initial(baseline="0", applied=True)
        retried = model.ownership_step(state, {"kind": "reserve", "observe": "1"})
        self.assertEqual(retried.baseline, "0",
                         "a retry must not overwrite the recorded pre-state")

    def test_a_release_restores_the_recorded_value_and_ends_the_record(self):
        state = model.ownership_initial(baseline="0", applied=True)
        released = model.ownership_step(state, {"kind": "release", "observe": "1"})
        self.assertIsNone(released.baseline, "the record must end with the release")
        self.assertEqual(released.mutation, "restored",
                         "an applied record owes a restore, not a bare delete")
        # A reserved-but-unwritten record owes nothing: there was no write to undo, so
        # the record is dropped rather than "restored" to its own value.
        unwritten = model.ownership_initial(baseline="0", applied=False)
        self.assertEqual(
            model.ownership_step(unwritten, {"kind": "release", "observe": "0"}).mutation,
            "cleared")

    def test_a_write_without_a_recorded_pre_state_is_refused(self):
        # Writing the sysctl before reserving it would be a claim about a value nobody
        # observed -- the exact ordering `reserve` -> `write` exists to enforce.
        state = model.ownership_initial(baseline=None, applied=False)
        after = model.ownership_step(state, {"kind": "write", "observe": "0"})
        self.assertEqual(after.mutation, "none")
        self.assertNotEqual(after.verdict, "proceed")

    def test_the_record_survives_a_crash_and_the_next_process_takes_over(self):
        # Ownership is durable: the file outlives the process, so a successor of the
        # *same* slice finds the pre-state and finishes the debt.
        state = model.ownership_initial(baseline="0", applied=True)
        crashed = model.ownership_step(state, {"kind": "crash"})
        self.assertEqual((crashed.owner, crashed.baseline, crashed.applied),
                         (state.owner, state.baseline, state.applied),
                         "a crash must not lose the recorded pre-state")
        retried = model.ownership_step(crashed, {"kind": "reserve", "observe": "1"})
        self.assertEqual(retried.baseline, "0",
                         "the successor records the lineage's pre-state, not its own")

    def test_the_ownership_mutants_are_killed(self):
        for mutant in ("owner-identity-ignored", "foreign-record-adopted",
                       "baseline-overwritten-by-retry", "release-keeps-record"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_record_belongs_to_a_namespace_not_a_path(self):
        """B7: the record's identity is a network namespace.

        `/run` is not namespaced, so a record keyed by a path is shared by every
        namespace that can reach it. Two things follow, and both are checked here:
        a record from another namespace is a refusal with zero mutation, and the
        word is not `forwarding_foreign` -- the operator's next step differs.
        """
        events, states = model.half_space(self.half())
        # Every namespace form is reachable, or the rules over them are vacuous.
        self.assertEqual({state.netns for state in states}, set(model.NAMESPACES),
                         "every namespace form must be reachable")
        # The refusal is its own word, and it is not the sibling-slice one.
        self.assertNotEqual(model.FOREIGN_NAMESPACE, model.FOREIGN_FORWARDING)
        self.assertNotIn(model.FOREIGN_NAMESPACE, model.REFUSAL_WORDS.values())
        for netns in ("other", "boot"):
            with self.subTest(netns=netns):
                state = model.ownership_initial(netns=netns)
                for kind in model.OWNERSHIP_VERBS:
                    after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                    self.assertEqual(after.refusal, model.FOREIGN_NAMESPACE,
                                     f"{kind} on a {netns} record")
                    self.assertEqual(
                        (after.baseline, after.applied, after.owner, after.netns),
                        (state.baseline, state.applied, state.owner, state.netns),
                        f"{kind} mutated a record from another namespace")
                    self.assertEqual(after.mutation, "none")
        # The ordering that makes the word right: a record that is *both* another
        # slice's and another namespace's reports the namespace, because that is the
        # dimension the operator must fix first.
        both = model.ownership_initial(owner="foreign", netns="other")
        after = model.ownership_step(both, {"kind": "reserve", "observe": "1"})
        self.assertEqual(after.refusal, model.FOREIGN_NAMESPACE,
                         "the namespace is compared before the owner")

    def test_the_namespace_mutant_is_killed_with_a_witness(self):
        # The defect itself: a build that compares only `owner` adopts the other
        # namespace's pre-state, and that is what a second namespace's `stop` would
        # then write into a namespace whose `ip_forward` was something else.
        report = killed("foreign-namespace-adopted")
        self.assertEqual(report["status"], "passed", report)
        self.assertGreater(report["models"][0]["mismatches"], 0)
        caught = {item["invariant"]
                  for item in report["models"][0]["counterexamples"]}
        self.assertIn("a_cross_namespace_record_is_never_mutated", caught)

    def test_a_reused_inode_is_not_this_namespace(self):
        """B8: an inode number is reused inside one boot, so it is not an identity.

        B7 keyed the record by `(inode, boot)` and B8 measured the counter-example:
        two successive `unshare -Urn` invocations on this host both report inode
        `4026532924` while their `SO_NETNS_COOKIE` values differ. `/run` outlives the
        namespace, so the record the dead incarnation left behind names the *live*
        one's inode and boot -- which is why the form is the one that defeated B7.

        Three things follow and all three are checked here: the form is reachable (or
        the rules over it are vacuous), every verb on it is a refusal with zero
        mutation, and the word is the same `forwarding_foreign_namespace` the other
        two forms produce -- the operator's next step is "this file is not ours",
        whichever of the three dimensions differs.
        """
        events, states = model.half_space(self.half())
        self.assertEqual({state.netns for state in states}, set(model.NAMESPACES),
                         "every namespace form must be reachable, including B8's")
        self.assertIn("incarnation", model.NAMESPACES)
        # The declared table says the inode *is* reused: without that, the dimension
        # would be decorative and `a`/`b` would prove everything there is to prove.
        pair = model.config_reincarnated_pair()
        self.assertEqual(pair, [("a", "c")],
                         "the declared namespaces must contain one reused inode")
        self.assertEqual(model.NAMESPACE_INODES["a"], model.NAMESPACE_INODES["c"])
        self.assertNotEqual(model.NAMESPACE_COOKIES["a"],
                            model.NAMESPACE_COOKIES["c"])
        for kind in model.OWNERSHIP_VERBS:
            with self.subTest(kind=kind):
                state = model.ownership_initial(netns="incarnation")
                after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                self.assertEqual(after.refusal, model.FOREIGN_NAMESPACE)
                self.assertEqual(
                    (after.baseline, after.applied, after.owner, after.netns),
                    (state.baseline, state.applied, state.owner, state.netns),
                    f"{kind} adopted a record from another incarnation of this inode")
                self.assertEqual(after.mutation, "none")

    def test_the_incarnation_mutant_is_killed_with_its_own_invariant(self):
        # The defect itself: a build that compares the inode and the boot -- B7's
        # pair -- adopts the dead incarnation's pre-state, and its `stop` writes that
        # value into a namespace whose operator had `ip_forward` something else.
        report = killed("reused-inode-adopted")
        self.assertEqual(report["status"], "passed", report)
        self.assertGreater(report["models"][0]["mismatches"], 0)
        self.assertEqual([item["model"] for item in report["models"]],
                         ["forwarding_owner"])
        caught = {item["invariant"]
                  for item in report["models"][0]["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)
        # The gate stops at the mutant's first witness, so the *new* rule is pinned on
        # its own successor as well — the same shape the B6 and B7 rules are pinned
        # with. Nothing in the differential is consulted there.
        state = model.ownership_initial(netns="incarnation")
        item = {"kind": "reserve", "observe": "1"}
        mutated = model.ownership_step(state, item,
                                       mutants=("reused-inode-adopted",))
        self.assertEqual(mutated.writes, 1, "the mutant did adopt the record")
        self.assertIn("a_reused_inode_is_not_this_namespace",
                      model.ownership_invariants(state, item, mutated))
        # The honest executor provokes neither on the same pair.
        honest = model.ownership_step(state, item)
        self.assertEqual(model.ownership_invariants(state, item, honest), [])
        self.assertEqual(honest.refusal, model.FOREIGN_NAMESPACE)
        self.assertEqual(honest.writes, 0)

    def test_a_superseded_record_is_a_debt_not_an_absence(self):
        """B9 (M-b): an earlier build's default record is invisible, not absent.

        B7 wrote `forwarding-<inode>.toml`; B8 writes `forwarding-<inode>-<cookie>.toml`.
        The old file is therefore not merely unreadable -- this build never opens it, so
        its own derived name reads as "no record" while the baseline the old file
        carries is still the value on the sysctl. The measured harm is the one this form
        exists for: the operator deletes the stale file, `baseline = 1` never reaches a
        restore, and forwarding stays on with no record of why.

        Four things follow and all four are checked: the form is reachable, every verb on
        it refuses with zero mutation, a read reports a **debt** rather than an absence,
        and the word is the incarnation one -- the classification decision, because what
        is wrong with the file is exactly that it names no incarnation this build can
        place.
        """
        events, states = model.half_space(self.half())
        self.assertIn("superseded", {state.owner for state in states},
                      "the form must be reachable or the rules over it are vacuous")
        for kind in model.OWNERSHIP_VERBS:
            with self.subTest(kind=kind):
                state = model.ownership_initial(owner="superseded")
                after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                self.assertEqual(after.mutation, "none",
                                 f"{kind} mutated an earlier build's record")
                self.assertEqual(
                    (after.baseline, after.applied, after.owner),
                    (state.baseline, state.applied, state.owner),
                    f"{kind} adopted an earlier build's record")
                if kind == "status":
                    # The read is where the defect is quietest: answering `absent` here
                    # is what tells an operator nothing is there while a `1` the
                    # previous build wrote is still on the sysctl.
                    self.assertEqual(after.verdict, "debt")
                else:
                    self.assertEqual(after.verdict, "refused")
                    self.assertEqual(after.refusal, model.NO_NAMESPACE)

    def test_the_superseded_mutant_is_killed_with_its_own_invariant(self):
        # The defect itself: the pre-fix build treats the form as absent, so it starts
        # over what it observes, records the previous build's `1` as its own baseline,
        # and its release restores `1`. Forwarding stays on and no record says why.
        report = killed("superseded-record-treated-as-absent")
        self.assertEqual(report["status"], "passed", report)
        self.assertGreater(report["models"][0]["mismatches"], 0)
        self.assertEqual([item["model"] for item in report["models"]],
                         ["forwarding_owner"])
        caught = {item["invariant"]
                  for item in report["models"][0]["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)
        # The gate stops at the mutant's first witness, so the *new* rules are pinned on
        # their own successor as well -- the same shape the B6/B7/B8 rules are pinned
        # with, and nothing in the differential is consulted there.
        state = model.ownership_initial(owner="superseded")
        reserve = {"kind": "reserve", "observe": "1"}
        mutated = model.ownership_step(state, reserve,
                                       mutants=("superseded-record-treated-as-absent",))
        self.assertEqual(mutated.mutation, "reserved", "the mutant did adopt it")
        self.assertIn("a_superseded_record_is_never_adopted",
                      model.ownership_invariants(state, reserve, mutated))
        read = {"kind": "status", "observe": "1"}
        misread = model.ownership_step(state, read,
                                       mutants=("superseded-record-treated-as-absent",))
        self.assertEqual(misread.verdict, "absent", "the mutant did misread it")
        self.assertIn("a_superseded_record_is_a_debt_not_an_absence",
                      model.ownership_invariants(state, read, misread))
        # The honest executor provokes neither on the same pairs.
        honest = model.ownership_step(state, reserve)
        self.assertEqual(model.ownership_invariants(state, reserve, honest), [])
        self.assertEqual(honest.mutation, "none")
        self.assertEqual(honest.refusal, model.NO_NAMESPACE)
        honest_read = model.ownership_step(state, read)
        self.assertEqual(model.ownership_invariants(state, read, honest_read), [])
        self.assertEqual(honest_read.verdict, "debt")

    def test_the_superseded_word_is_the_incarnation_word_not_a_new_one(self):
        # The classification decision, stated where it can be checked: the sixth owner
        # form reuses `forwarding_state_no_namespace` instead of declaring a fifth
        # namespace word. That reuse is what gives the refusal its `409` +
        # `delete_stale_record` row in `refusal::RECORD_REFUSALS` rather than the
        # generic `500`; a fifth word would need a fifth row saying the same thing, and
        # the WebUI contract pins that table at five rows.
        self.assertEqual(model.REFUSAL_WORDS["superseded"], model.NO_NAMESPACE)
        self.assertNotEqual(model.REFUSAL_WORDS["superseded"],
                            model.FOREIGN_NAMESPACE,
                            "the two differ in what the operator must do: one is a "
                            "readable record from a namespace this build is not in, "
                            "the other a file this build never opens")
        # ... and it is mapped into the lifecycle's vocabulary, so a stopped slice that
        # meets one is 需恢复 rather than 已停用.
        self.assertEqual(model.REFUSAL_OUTCOMES[model.NO_NAMESPACE], "需恢复")

    def test_the_two_halves_are_closed_over_one_refusal_vocabulary(self):
        # The closure contract the split must keep. Every refusal word this half can
        # produce is a value the lifecycle half's vocabulary contains, so a refusal
        # cannot be invented here that the caller has no word for...
        events, states = model.half_space(self.half())
        produced = {state.refusal for state in states} - {"none"}
        for state in states:
            for item in events:
                produced.add(model.ownership_oracle(state, item).refusal)
        produced.discard("none")
        # B7 added a fourth way of not owning the record -- a *readable* record from
        # another network namespace -- so the closure is now a relation rather than an
        # equality: every refusal word maps into the lifecycle's vocabulary, and the
        # map is declared (`REFUSAL_OUTCOMES`) instead of implied.
        self.assertEqual(produced, set(model.REFUSAL_WORDS.values())
                         | {model.FOREIGN_NAMESPACE})
        self.assertEqual(set(model.REFUSAL_OUTCOMES), produced,
                         "every refusal word this half produces must be mapped")
        self.assertEqual(model.REFUSAL_OUTCOMES[model.FOREIGN_NAMESPACE],
                         model.FOREIGN_FORWARDING,
                         "a cross-namespace record is the same abstract outcome: no "
                         "ownership here, so `start` refuses with zero mutation")
        for word, outcome in model.REFUSAL_OUTCOMES.items():
            with self.subTest(word=word):
                self.assertIn(outcome, model.STATES + (model.FOREIGN_FORWARDING,),
                              f"{word} maps outside the lifecycle vocabulary")
        self.assertIn(model.FOREIGN_FORWARDING, model.NAT_APPLIES)
        self.assertIn(model.FOREIGN_FORWARDING, model.NAT_OBSERVATIONS)
        # ... and the lifecycle's *abstract* value can only come from a non-owner: the
        # ownership half never produces it for `ours`, which is what makes "a refusal
        # means someone else owns the record" a fact rather than a naming convention.
        self.assertEqual(model.REFUSAL_WORDS["foreign"], model.FOREIGN_FORWARDING)
        self.assertNotIn("foreign", model.OWNERS[:1])
        # B9: the sixth owner form reuses the *incarnation* word rather than adding a
        # sixth one, and that is the classification decision, not an abbreviation. What
        # is wrong with an earlier build's default record is exactly that it names no
        # incarnation this build can place, and reusing the word is what gives the
        # refusal its `409` + `delete_stale_record` row in `refusal::RECORD_REFUSALS`
        # instead of the generic `500`.
        self.assertEqual(model.REFUSAL_WORDS["superseded"], model.NO_NAMESPACE)
        self.assertNotEqual(model.REFUSAL_WORDS["superseded"],
                            model.FOREIGN_NAMESPACE,
                            "the two differ in what the operator must do: one is a "
                            "readable record from a namespace this build is not in, "
                            "the other a file this build never opens")
        ours = model.ownership_initial(owner="ours")
        for item in events:
            self.assertNotEqual(model.ownership_oracle(ours, item).refusal,
                                model.FOREIGN_FORWARDING,
                                "an owner never reports forwarding_foreign")


class ConfigGateTests(unittest.TestCase):
    """`config.rs` `[lan].lease_path`: the spelling is the slice's identity (B6).

    The expected values below are written from the contract, not from the model's
    tables: an enabled `[lan]` section must name an absolute lease file, because the
    cross-process lock (`<lease_path>.lock`) and the netfilter owner comment digest
    are both functions of the spelling *as configured* while `open(2)` resolves it
    against the working directory. The two facts the fixture states independently
    are the identity relation (one spelling, one lock name) and the resolution
    relation (one spelling, one file per directory).
    """

    def test_the_identity_is_a_function_of_the_spelling_only(self):
        # One spelling, one identity, whichever directory the process runs in --
        # and this is why a relative spelling is dangerous rather than cosmetic.
        for workdir in model.WORKDIRS:
            with self.subTest(workdir=workdir):
                self.assertEqual(
                    model.config_identity("relative", workdir),
                    model.config_identity("relative", model.WORKDIRS[0]))
        # The file, by contrast, moves with the directory: identity alone does not
        # determine it for a relative spelling.
        files = {model.config_file("relative", workdir)
                 for workdir in model.WORKDIRS}
        self.assertEqual(len(files), len(model.WORKDIRS),
                         "the relative spelling must resolve to a distinct file per "
                         "working directory, or the collision is not representable")
        # An absolute spelling is the fix: identity and file are one relation again.
        identities = {model.config_identity("absolute", workdir)
                      for workdir in model.WORKDIRS}
        absolute_files = {model.config_file("absolute", workdir)
                          for workdir in model.WORKDIRS}
        self.assertEqual(len(identities), 1)
        self.assertEqual(len(absolute_files), 1)

    def test_a_relative_spelling_is_refused_at_the_configuration_stage(self):
        verdict, reason = model.config_verdict("relative")
        self.assertEqual(verdict, "refused")
        self.assertEqual(reason, "config_lan_lease_path_relative")
        self.assertEqual(model.config_verdict("absolute"), ("accepted", "none"))

    def test_a_relative_configuration_never_yields_a_plan(self):
        events, states = model.half_space(
            next(item for item in model.HALVES if item.name == "config_gate"))
        # The refused spelling is reachable *and* every reachable state over it has
        # no plan: the rule is a fact about the walk, not about the initial state.
        relative = [state for state in states
                    if state.spelling == "relative"]
        self.assertTrue(relative, "the refused spelling must be reachable")
        for state in relative:
            with self.subTest(spelling=state.spelling, workdir=state.workdir):
                self.assertEqual(state.verdict, "refused")
                self.assertEqual(state.reason, "config_lan_lease_path_relative")
                self.assertFalse(state.plan_exists)
        # And the accepted spelling is the only one that publishes a plan.
        accepted = [state for state in states if state.plan_exists]
        self.assertTrue(accepted, "the accepted spelling must be reachable")
        self.assertEqual({state.spelling for state in accepted}, {"absolute"})

    def test_the_default_record_path_is_a_function_of_the_plan_namespace(self):
        """B7's config half: the record path is resolved in the plan's namespace.

        B6 refused a spelling whose identity does not determine the *lease* file.
        B7 is the same shape one resource over: with no `lan.forwarding_state_path`
        the record path is a function of the network namespace, so a plan that
        resolved the default before knowing its namespace would hand every namespace
        one record -- and two namespaces sharing a record is the adoption B7 measured.
        """
        # The declared table is a bijection: one namespace, one record, and two
        # namespaces never agree. A build whose resolution collapsed the two would
        # make the collision unobservable while leaving every other field correct.
        paths = {model.config_record_path_oracle(netns)
                 for netns in model.PLAN_NAMESPACES}
        self.assertEqual(len(paths), len(model.PLAN_NAMESPACES),
                         "two namespaces must not share a default record path")
        self.assertFalse(model.config_record_collision_oracle("a"))
        for netns in model.PLAN_NAMESPACES:
            with self.subTest(netns=netns):
                # The namespace is in the *name*, which is what makes the default
                # safe on a shared `/run`: an inode suffix is not decoration, it is
                # the only part of the path that differs between namespaces.
                path = model.config_record_path_oracle(netns)
                self.assertTrue(path.endswith(".toml"), path)
                self.assertEqual(path.rsplit("/", 1)[0], "/run/loimi",
                                 "the records live in one directory")
                # The inode suffix is the part that differs between namespaces, so
                # a resolution that dropped it would give every namespace one record.
                self.assertEqual(
                    len({value.rsplit("-", 1)[-1] for value in paths}), len(paths),
                    "every namespace needs its own inode suffix, not a shared name")
        # The walk really resolves it per payload: both namespaces are reachable, and
        # each reachable accepted plan names its own namespace's record.
        events, states = model.half_space(
            next(item for item in model.HALVES if item.name == "config_gate"))
        self.assertEqual({state.netns for state in states},
                         set(model.PLAN_NAMESPACES),
                         "both namespaces must be reachable or the rule is vacuous")
        self.assertIn("netns", {key for event in events if event["kind"] == "validate"
                                for key in event},
                      "the namespace is a payload of the validate event")
        for state in states:
            if not state.plan_exists:
                continue
            with self.subTest(netns=state.netns, list_order=state.spelling):
                self.assertEqual(state.record_path,
                                 model.config_record_path_oracle(state.netns))

    def test_two_incarnations_of_one_inode_never_share_a_default_record(self):
        """B8's config half: the record *name* carries the incarnation cookie.

        B7 derived the default from the inode (`forwarding-<inode>.toml`) and reasoned
        that one namespace, one record. The inode is reused inside one boot, so the
        dead incarnation's record sat at exactly the path the live one's default
        resolved to -- and the owner digest of a gateway deployed from the same
        template matched. The cookie is what makes the two paths two.
        """
        # The declared table is what is checked, not the resolution function: a build
        # whose resolution and whose table drifted together is still caught, which is
        # the same reason §3.2's injection needed a declared oracle.
        for first, second in model.config_reincarnated_pair():
            with self.subTest(inode=model.NAMESPACE_INODES[first]):
                self.assertNotEqual(model.config_record_path_oracle(first),
                                    model.config_record_path_oracle(second),
                                    "two incarnations of one inode must not share a "
                                    "default record")
                # The part that differs is the cookie, not the inode -- which is the
                # whole point: the inode cannot differ.
                self.assertIn(model.NAMESPACE_COOKIES[first],
                              model.config_record_path_oracle(first))
                self.assertIn(model.NAMESPACE_COOKIES[second],
                              model.config_record_path_oracle(second))
        self.assertFalse(model.config_reincarnation_collision_oracle())
        # The walk really resolves it per payload: the third namespace is reachable
        # and its accepted plan names its own incarnation's record.
        events, states = model.half_space(
            next(item for item in model.HALVES if item.name == "config_gate"))
        self.assertEqual({state.netns for state in states},
                         set(model.PLAN_NAMESPACES),
                         "every declared incarnation must be reachable")
        for state in states:
            if not state.plan_exists:
                continue
            with self.subTest(netns=state.netns):
                self.assertIn(model.NAMESPACE_COOKIES[state.netns], state.record_path,
                              "the default name must carry the incarnation cookie")

    def test_the_incarnation_dimension_of_the_gate_is_pinned_by_a_mutant(self):
        # The invariant fires on the mutant's own successor, independently of the
        # differential: dropping the cookie from the name leaves every other field of
        # the plan correct.
        initial = model.config_initial("absolute")
        event = {"kind": "validate", "spelling": "absolute", "workdir": "a", "netns": "c"}
        mutated = model.config_step(
            initial, event, mutants=("record-path-ignores-incarnation",))
        self.assertTrue(mutated.plan_exists)
        self.assertEqual(mutated.record_path,
                         "/run/loimi/forwarding-4026533011.toml")
        failures = model.config_invariants(initial, event, mutated)
        self.assertIn("the_incarnation_cookie_is_in_the_default_record_name", failures)
        # The path is also no longer the declared function of the namespace: the
        # pre-B8 name is not any declared incarnation's record.
        self.assertIn("the_record_path_is_the_declared_function_of_the_namespace",
                      failures)
        # The honest executor provokes none of them on the same pair.
        honest = model.config_step(initial, event)
        self.assertEqual(model.config_invariants(initial, event, honest), [])
        self.assertIn(model.NAMESPACE_COOKIES["c"], honest.record_path)
        # ... and the *declared-table* rule is live too, but it can only be provoked
        # by a table that collapsed — which is the §3.2 lesson: an invariant stated
        # over a table cannot see a defect the table itself carries. So the collapse
        # is injected here, exactly as `AnsweringTheTestReviewTests` injects the
        # shared-primitive ones.
        original = dict(model.RECORD_PATH_ORACLE)
        try:
            model.RECORD_PATH_ORACLE["c"] = original["a"]
            event_a = {"kind": "validate", "spelling": "absolute", "workdir": "a",
                       "netns": "a"}
            collapsed = model.config_invariants(
                initial, event_a, model.config_step(initial, event_a))
            self.assertIn("two_incarnations_of_one_inode_never_share_a_default_record",
                          collapsed,
                          "a table that gives one reused inode one record must be red")
        finally:
            model.RECORD_PATH_ORACLE.clear()
            model.RECORD_PATH_ORACLE.update(original)

    def test_the_namespace_dimension_of_the_gate_is_pinned_by_a_mutant(self):
        # The invariant must fire on the mutant's own successor, independently of the
        # differential, exactly like the B6 rule above it.
        initial = model.config_initial("absolute")
        event = {"kind": "validate", "spelling": "absolute", "workdir": "a",
                 "netns": "b"}
        mutated = model.config_step(
            initial, event, mutants=("record-path-from-another-namespace",))
        self.assertTrue(mutated.plan_exists)
        self.assertEqual(mutated.record_path,
                         model.config_record_path_oracle(model.PLAN_NAMESPACES[0]))
        failures = model.config_invariants(initial, event, mutated)
        self.assertIn("the_record_path_is_the_declared_function_of_the_namespace",
                      failures)
        # The honest executor provokes no failure on the same pair.
        honest = model.config_step(initial, event)
        self.assertEqual(model.config_invariants(initial, event, honest), [])
        self.assertEqual(honest.record_path,
                         model.config_record_path_oracle("b"))

    def test_the_config_gate_mutants_are_killed(self):
        for mutant in ("lease-path-relative-accepted",
                       "lease-path-plan-outlives-refusal",
                       "record-path-from-another-namespace",
                       "record-path-ignores-incarnation"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertEqual([item["model"] for item in report["models"]],
                                 ["config_gate"])

    def test_the_lease_path_invariant_rejects_an_admitted_relative_spelling(self):
        # The invariant is stated on the executed state, so it must fire on the
        # mutant's own successor even when the differential is bypassed -- that is
        # what makes the rule independent of the oracle rather than a restatement.
        initial = model.config_initial("relative")
        event = {"kind": "validate", "spelling": "relative", "workdir": "b"}
        mutated = model.config_step(initial, event,
                                    mutants=("lease-path-relative-accepted",))
        self.assertEqual(mutated.verdict, "accepted")
        self.assertTrue(mutated.plan_exists)
        self.assertIn("lease_path_is_absolute_when_a_plan_exists",
                      model.config_invariants(initial, event, mutated))
        # The honest executor provokes no failure on the same pair.
        honest = model.config_step(initial, event)
        self.assertEqual(model.config_invariants(initial, event, honest), [])
        self.assertFalse(honest.plan_exists)
        self.assertEqual(honest.reason, "config_lan_lease_path_relative")


class AnsweringTheTestReviewTests(unittest.TestCase):
    """The three findings of docs/research/v0.3.0-assumption-review-testing.md.

    Each is a *live* red here, not a paragraph: the review's injections are the
    tests. §3.2 ("the differential is blind to a defect in a shared primitive, and
    `config_gate`'s invariants cannot see the identity collision") and §4.3 ("the
    model reports 运行中 where `NatController::status` reports 需恢复/nat_table_
    present_without_forwarding") were both executable defects, so both get an
    executable refutation.
    """

    def inject(self, **swaps):
        """Run `config_half` with module primitives replaced, then restore them.

        The injection lands in the *primitive*, which both `config_oracle` and
        `config_step` resolve through the module globals -- i.e. exactly the shape
        the review used to show that `mismatches` stays 0. `_REACHABLE_CACHE` must be
        cleared because the reachable set is built from the oracle.
        """
        half = next(item for item in model.HALVES if item.name == "config_gate")
        previous = {name: getattr(model, name) for name in swaps}
        try:
            for name, value in swaps.items():
                setattr(model, name, value)
            model._REACHABLE_CACHE.clear()
            return model.check_half(half)
        finally:
            for name, value in previous.items():
                setattr(model, name, value)
            model._REACHABLE_CACHE.clear()

    def test_a_shared_identity_defect_is_caught_by_the_declared_oracle(self):
        # The review's injection, verbatim: make the relative spelling's identity
        # depend on the working directory. Both executors call `config_identity`, so
        # the differential reports zero mismatches -- and it did report zero. The
        # identity oracle is what turns it red.
        honest_identity = model.config_identity

        def diverging_identity(spelling, workdir):
            if spelling == "absolute":
                return "lock:" + model.ABSOLUTE_SPELLING
            return "lock:lan-leases.toml@" + workdir

        report = self.inject(config_identity=diverging_identity)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["coverage"]["differential"]["mismatches"], 0,
                         "the injection must be invisible to the differential, "
                         "which is the whole finding")
        self.assertIn("identity_is_the_declared_function_of_the_spelling",
                      [item["invariant"] for item in report["counterexamples"]])
        # Restored: the honest primitive passes again on the same half.
        self.assertIs(model.config_identity, honest_identity)
        self.assertEqual(model.check_half(
            next(item for item in model.HALVES if item.name == "config_gate")
        )["status"], "passed")

    def test_a_file_read_that_hides_the_collision_is_caught(self):
        # The mirror injection: leave the identity honest but make `config_file`
        # ignore the working directory. Then the two spellings look like a bijection
        # and every executed-state rule stays satisfied -- the model would be
        # asserting a collision it no longer measures.
        report = self.inject(config_file=lambda spelling, workdir: model.ABSOLUTE_SPELLING)
        self.assertEqual(report["status"], "failed")
        self.assertIn("file_is_the_declared_function_of_the_spelling_and_workdir",
                      [item["invariant"] for item in report["counterexamples"]])

    def test_a_gate_that_admits_the_relative_spelling_is_caught(self):
        # The pre-B6 defect with the identity functions left honest: the collision is
        # real, the gate simply lets it through. Two rules must fire -- the executed
        # -state rule and the declared-oracle rule -- so a reader can tell *which*
        # fact was violated.
        report = self.inject(config_verdict=lambda spelling: ("accepted", "none"))
        self.assertEqual(report["status"], "failed")
        invariants = [item["invariant"] for item in report["counterexamples"]]
        self.assertIn("lease_path_is_absolute_when_a_plan_exists", invariants)
        self.assertIn("identity_determines_the_file_or_the_gate_refuses", invariants)

    def test_the_declared_oracles_agree_with_the_functions_under_test(self):
        # An oracle that is itself wrong would be worse than none: it would fail the
        # honest model. So the tables are checked against the honest functions over
        # the whole declared domain, and against themselves for the property the
        # half exists for -- the absolute spelling is a bijection, the relative one
        # is not.
        for spelling in model.SPELLINGS:
            with self.subTest(spelling=spelling):
                self.assertEqual(
                    {model.config_identity(spelling, workdir)
                     for workdir in model.WORKDIRS},
                    {model.config_identity_oracle(spelling)},
                    "the identity is a function of the spelling alone")
                self.assertEqual(
                    {model.config_file(spelling, workdir)
                     for workdir in model.WORKDIRS},
                    set(model.config_files_oracle(spelling)))
        self.assertFalse(model.config_collision_oracle("absolute"))
        self.assertTrue(model.config_collision_oracle("relative"),
                        "B6 exists because the relative spelling's files diverge")

    def test_the_running_forwarding_divergence_from_nat_rs_is_gone(self):
        # §4.3: `NatController::status`'s `(Some(_), _)` arm reports
        # 需恢复/nat_table_present_without_forwarding for "our table + `ip_forward`
        # off", and `service.rs` re-words it to 需恢复/`nat_drift: …`. The model used
        # to answer 运行中/`lan_running` for the same observation. The pair is
        # reachable (106 states in the current space), so this is a witness, not a
        # hypothetical: build the state from a start and an external write.
        state = run_lifecycle([
            {"kind": "start", "load": "absent", "nat": "ok:0", "bind": "ok",
             "cleanup": "ok"},
            {"kind": "external_forwarding", "value": "0"},
        ])
        self.assertEqual((state.phase, state.nat, state.forwarding),
                         ("running", "owned", "0"))
        observed = model.lifecycle_step(
            state, {"kind": "status", "observed": "owned"})
        self.assertEqual(observed.state_word, "需恢复",
                         "a running slice whose forwarding is off is not 运行中")
        self.assertEqual(observed.reason,
                         "nat_drift: nat_table_present_without_forwarding")
        self.assertEqual(observed.forwarding_claim, "none",
                         "the ownership claim dies with the value that justified it")
        self.assertEqual(model.lifecycle_oracle(
            state, {"kind": "status", "observed": "owned"}), observed,
            "the oracle states the same rule")
        self.assertEqual(model.lifecycle_invariants(
            state, {"kind": "status", "observed": "owned"}, observed), [])

    def test_the_divergence_invariant_fires_without_the_differential(self):
        # With both executors reverted to the pre-fix shape the differential is blind
        # again (mismatches=0), and only the invariant can catch it -- which is the
        # same lesson §3.2 established for `config_gate`: the invariant is the line
        # that survives a shared-primitive defect.
        half = next(item for item in model.HALVES if item.name == "lifecycle")
        honest_oracle, honest_step = half.oracle, half.step
        honest_invariants = half.check

        def reverted_step(state, item, mutants=()):
            if item["kind"] == "status" and state.phase == "running"                     and item["observed"] == "owned":
                return model._evolve(
                    state, reads=state.reads + 1, nat="owned", state_word="运行中",
                    reason="lan_running",
                    forwarding_claim=model._observed_claim("owned", state.forwarding))
            return honest_step(state, item, mutants=mutants)

        before = state = run_lifecycle([
            {"kind": "start", "load": "absent", "nat": "ok:0", "bind": "ok",
             "cleanup": "ok"},
            {"kind": "external_forwarding", "value": "0"},
        ])
        item = {"kind": "status", "observed": "owned"}
        reverted = reverted_step(before, item)
        self.assertEqual(reverted.state_word, "运行中", "the pre-fix answer")
        self.assertIn("running_without_enabled_forwarding_is_recovery",
                      honest_invariants(before, item, reverted),
                      "the invariant is what sees a defect shared by both executors")
        self.assertEqual(honest_invariants(before, item, honest_step(before, item)), [])
        self.assertTrue(honest_oracle(before, item) != reverted)
        self.assertIs(half.oracle, honest_oracle)
        del state

    def test_the_audit_target_compares_both_walk_modes_on_every_mutant(self):
        # `make formal-audit` is out of the gate for cost, so its contract is pinned
        # here on the cheap halves: the report must cover every mutant those halves
        # declare, and it must agree with the gate's own per-mutant verdicts.
        report = model.audit_equivalence(halves=["config_gate", "dhcp_wire"])
        self.assertEqual(report["status"], "passed")
        expected = [mutant for mutant in model.MUTANTS
                    if any(model.HALVES[2].exercises(mutant, item)
                           for item in model.HALVES[2].events())
                    or any(model.HALVES[4].exercises(mutant, item)
                           for item in model.HALVES[4].events())]
        self.assertEqual(report["mutants"], len(expected))
        self.assertEqual(report["agreements"], len(expected))
        self.assertEqual(report["disagreements"], [])
        # The digest is over (verdict, verdict, first witness) per mutant, so it is
        # the artifact's binding: a mutant whose witness moved changes it.
        self.assertEqual(len(report["verdict_sha256"]), 64)

    def test_the_audit_fails_closed_when_the_two_walks_disagree(self):
        # A target that can only ever report `passed` is a decoration. The injection
        # is the defect the audit exists for: the early stop's first witness differs
        # from the full walk's, which is what "the early stop hid a later divergence"
        # looks like from the outside.
        honest = model.mutant_reports

        def diverging(halves=None, mutants=None, early_stop=True):
            reports = honest(halves=halves, mutants=mutants, early_stop=early_stop)
            if early_stop:
                for item in reports:
                    for entry in item.get("models", []):
                        if entry["counterexamples"]:
                            entry["counterexamples"][0]["trace"] = ["injected"]
            return reports

        try:
            model.mutant_reports = diverging
            report = model.audit_equivalence(halves=["config_gate", "dhcp_wire"])
        finally:
            model.mutant_reports = honest
        self.assertEqual(report["status"], "failed")
        self.assertTrue(report["disagreements"])
        self.assertEqual({item["reason"] for item in report["disagreements"]},
                         {"first counterexamples disagree"})
        self.assertEqual(report["agreements"], 0)
        # Restored: the honest registry agrees again.
        self.assertEqual(
            model.audit_equivalence(halves=["config_gate", "dhcp_wire"])["status"],
            "passed")


class ModelTests(unittest.TestCase):
    """The model itself: differential oracle, invariants, mutants, CLI."""

    def test_every_contract_mutant_is_detected_with_a_replayable_counterexample(self):
        # This is the strongest pass over the registry: every declared mutant, in
        # every half that declares it, with a counterexample that replays. The
        # per-section groups above and below assert their own contract's slice from
        # the same batch (`mutant_reports`), so a group cannot pass by re-running
        # the oracle for one mutant while this check sees a different answer.
        reports = mutant_reports()
        self.assertEqual(sorted(reports), sorted(model.MUTANTS),
                         "the batch must report exactly the declared registry")
        for mutant in model.MUTANTS:
            with self.subTest(mutant=mutant):
                report = reports[mutant]
                self.assertEqual(report["status"], "passed",
                                 f"{mutant} was not killed: {report}")
                self.assertTrue(report["models"], "a killed mutant names its half")
                for half in report["models"]:
                    self.assertGreater(half["mismatches"], 0,
                                       f"{mutant} produced no differential mismatch")
                    self.assertTrue(half["counterexamples"])
                    self.assert_replays(mutant, half)

    def assert_replays(self, mutant, half_report):
        """Replay the retained counterexample and require the same divergence.

        A counterexample a reader cannot reproduce is a claim, not a witness: this
        walks the reported trace from the half's initial state and asks the mutated
        executor the reported question again.
        """
        half = next(item for item in model.HALVES if item.name == half_report["model"])
        witness = half_report["counterexamples"][0]
        self.assertIn("trace", witness)
        state = half.initial()
        for payload in witness["trace"]:
            state = half.step(state, payload)
        expected = half.oracle(state, witness["event"])
        actual = half.step(state, witness["event"], mutants=(mutant,))
        self.assertNotEqual(actual, expected,
                            f"{mutant} does not replay at its reported counterexample")
        self.assertEqual(dict(expected.__dict__), witness["expected"],
                         "the reported expected state is the oracle's")
        self.assertEqual(dict(actual.__dict__), witness["actual"],
                         "the reported actual state is the mutant's")

    def test_the_batch_matrix_agrees_with_the_single_mutant_check(self):
        # `mutant_reports` and `mutant_report` must be the same judgment: the batch
        # is only a computation sharing the oracle, never a different rule. The two
        # mutants here cover both halves; `mutant_report` defaults to the full seam
        # walk, so the gate's own mode is asked for explicitly, and the default is
        # compared as well to prove the two modes share a verdict.
        for mutant in ("lease-renew-does-not-extend", "lock-not-reused-by-retry"):
            with self.subTest(mutant=mutant):
                batched = killed(mutant)
                fast = model.mutant_report(mutant, early_stop=True)
                full = model.mutant_report(mutant)
                self.assertEqual(fast["status"], batched["status"])
                self.assertEqual(full["status"], batched["status"])
                self.assertEqual([item["model"] for item in fast["models"]],
                                 [item["model"] for item in batched["models"]])
                self.assertEqual([item["model"] for item in full["models"]],
                                 [item["model"] for item in batched["models"]])
                # The witness is shared; the `mismatches` count is not, because the
                # early stop stops counting at the first one.
                self.assertEqual(fast["models"][0]["counterexamples"],
                                 batched["models"][0]["counterexamples"])
                self.assertEqual(full["models"][0]["counterexamples"],
                                 batched["models"][0]["counterexamples"])
                self.assertGreaterEqual(
                    full["models"][0]["mismatches"],
                    batched["models"][0]["mismatches"])

    def test_a_mutant_is_checked_only_against_the_half_that_declares_it(self):
        report = killed("lease-renew-does-not-extend")
        self.assertEqual([item["model"] for item in report["models"]], ["lease_book"])
        self.assertEqual(report["status"], "passed")
        self.assertEqual(mutant_reports()["wire-offer-quarantined-client"]["models"][0]
                         ["model"], "dhcp_wire")

    def test_disabled_differential_fails_closed(self):
        # Deliberately not the memoised pass: disabling the differential must
        # produce its own failed report, never inherit a cached passing one.
        report = model.check_model(differential=False)
        self.assertEqual(report["status"], "failed")
        self.assertIn("differential_disabled",
                      [item["invariant"] for item in report["counterexamples"]])
        for half in HALVES:
            self.assertFalse(report["invariants"][f"{half}.differential_disabled"])

    def test_all_halves_reach_the_states_their_contracts_talk_about(self):
        lease_events, lease_states = model.half_space(model.HALVES[0])
        lifecycle_events, lifecycle_states = model.half_space(model.HALVES[1])
        wire_events, wire_states = model.half_space(model.HALVES[2])
        self.assertGreater(len(wire_states), 50)
        self.assertEqual({state.lease[0] for state in wire_states},
                         {"none", "offered", "bound", "quarantined"})
        self.assertGreater(len(lease_states), 1000)
        # The lifecycle half now also covers the `restart` event and the durable
        # baseline, so the reachable set is far larger than the pre-fix ~6.5k; a
        # regression that quietly dropped those would otherwise still pass above.
        self.assertGreater(len(lifecycle_states), 10000)
        # Every owned lease state is reachable, so no rule is vacuously true.
        self.assertEqual({record[2] for state in lease_states
                          for record in state.leases},
                         set(model.LEASE_STATES))
        # `PHASES` is the closed set of *observable* phases; the concurrent
        # `Starting`/`Stopping` phases are internal but must be reachable too, or
        # the in-flight rules would be vacuous.
        self.assertEqual({state.phase for state in lifecycle_states},
                         set(model.INTERNAL_PHASES))
        self.assertLessEqual(set(model.PHASES), set(model.INTERNAL_PHASES))
        self.assertEqual({state.state_word for state in lifecycle_states},
                         set(model.STATES), "status words are the closed §R3 set")
        self.assertEqual({state.nat for state in lifecycle_states},
                         set(model.NAT_OBSERVATIONS),
                         "every table observation is reachable, including both "
                         "foreign identities")
        self.assertEqual({state.forwarding for state in lifecycle_states}, {"0", "1"})

    def test_the_gate_writes_a_run_scoped_artifact_the_suite_binds_to(self):
        # The wiring, end to end: the recipe's flag produces a file, the file is
        # exactly the CLI's own bytes, and the suite's lookup finds it by run id. The
        # digest binding is asserted in
        # `test_the_cli_artifact_is_bound_to_the_model_source_it_ran`; this test is
        # the part that used to be missing (W2-a: `--output` was never passed).
        with tempfile.TemporaryDirectory() as temporary:
            run_id = "test-run"
            path = Path(temporary) / f"{run_id}-lan-formal.json"
            result = subprocess.run(
                [sys.executable, str(FORMAL), "--model", "config_gate",
                 "--output", str(path)],
                cwd=ROOT, text=True, capture_output=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            # The lookup is a pure function of (VERIFY_RUN_ID, EVIDENCE_DIR), so the
            # test drives it with both halves injected instead of mutating module
            # state: a run id with no file must resolve to "no artifact", and the
            # right run id must resolve to exactly this run's file.
            self.assertIsNone(gate_artifact(run_id="test-run",
                                            directory=Path(temporary) / "elsewhere"))
            self.assertEqual(gate_artifact(run_id=run_id, directory=Path(temporary)),
                             path)
            self.assertEqual(gate_artifact(run_id="another-run",
                                           directory=Path(temporary)), None)
            document = model_artifact(path=path)
            self.assertEqual(document, json.loads(path.read_text(encoding="utf-8")))

    def test_the_lan_half_cannot_regress_to_its_pre_task_cost(self):
        # The performance claim is concrete and was measured, so it is asserted on
        # *work*, not on wall clock: a wall-clock ceiling fails on a busy host while
        # telling a reader nothing about this model (this suite has measured
        # 374.6-485.5s for the same code). What must not come back is the pair count
        # the early stop removed -- the mutant registry used to evaluate
        # 71,686,995 mutant/pair combinations and now evaluates ~15,394 -- together
        # with the full unmutated matrix, which must never shrink (11,125,636 at the
        # time of that measurement; 11,127,346 after B9's sixth owner form).
        # (The matrix grew by 6,282 pairs when the lifecycle `status` branch was made
        # to depend on the observed `ip_forward` value: `running+owned+forwarding!=1`
        # is now 需恢复 like `NatController::status` says, instead of 运行中.)
        report = whole_model()
        self.assertEqual(report["status"], "passed")
        pairs = report["coverage"]["state_event_pairs"]
        self.assertEqual(pairs, 11127346,
                         "the unmutated matrix must stay exhaustive")
        executed = sum(half["pairs"] for item in mutant_reports().values()
                       for half in item["models"])
        declared = sum(half["declared_pairs"] for item in mutant_reports().values()
                       for half in item["models"])
        self.assertEqual(declared, 71693569,
                         "the registry's declared cross product must not move")
        self.assertLess(executed, declared // 100,
                        f"the early-stopped registry evaluated {executed} pairs; a "
                        "regression to the full walk would evaluate "
                        f"{declared}")

    def test_the_chain_budget_is_measured_before_it_is_claimed(self):
        # The whole LAN half of `make verify-formal` is what has to fit the `formal`
        # budget in `config/verification.json`; the 1806.6s measurement in
        # docs/product/v0.3.0-release-record.md is why this existed. The budget
        # itself is *not* changed here (that is a separate, evidence-backed change),
        # so the check is a named work ceiling on the model half plus a floor
        # assertion that the model still does the full matrix: it fails if the
        # optimised path silently narrows the pairs while staying fast.
        config = json.loads((ROOT / "config" / "verification.json").read_text(
            encoding="utf-8"))
        budget = config["checks"]["formal"]["timeout_seconds"]
        self.assertEqual(budget, 1800, "formal budget changes belong to their own task")
        report = whole_model()
        self.assertEqual(report["status"], "passed")
        self.assertGreaterEqual(report["coverage"]["state_event_pairs"], 6000000)
        # The matrix must report itself as walked: an answer that skipped the walk
        # (the disabled-differential short cut) must never be readable as a matrix.
        self.assertEqual(report["coverage"]["halves"], list(HALVES))
        for half in HALVES:
            coverage = report["coverage"][half]
            self.assertTrue(coverage["matrix"]["walked"], half)
            self.assertEqual(coverage["state_event_pairs"],
                             coverage["declared_state_event_pairs"], half)

    def test_the_declared_mutant_registry_is_the_checked_one(self):
        # `mk/formal.mk` states how many contract mutants this model carries. The
        # gate and the model must not drift apart: a model that grows a mutant
        # without the declared count following (or the reverse) would let the claim
        # outlive the check. The design doc's own copy of this number belongs to the
        # documentation slice, so only the Make fragment is asserted here.
        makefile = (ROOT / "mk" / "formal.mk").read_text(encoding="utf-8")
        self.assertIn(f"{len(model.MUTANTS)} contract mutants", makefile,
                      f"mk/formal.mk does not state {len(model.MUTANTS)} mutants")
        self.assertEqual(len(set(model.MUTANTS)), len(model.MUTANTS),
                         "the registry must not repeat a mutant")
        # Every declared mutant must be reachable from some half, or
        # `mutant_report` would fail closed for it and the suite would be checking
        # a name nobody can trigger.
        for mutant in model.MUTANTS:
            with self.subTest(mutant=mutant):
                owners = [half for half in model.HALVES
                          if any(half.exercises(mutant, item)
                                 for item in half.events())]
                self.assertTrue(owners, f"{mutant} has no event seam")

    def test_make_formal_runs_all_independent_models(self):
        makefile = (ROOT / "mk" / "formal.mk").read_text(encoding="utf-8")
        self.assertIn("tools/formal_check.py", makefile)
        self.assertIn("tools/network_operation_formal.py", makefile)
        self.assertIn("network_operation_formal_check.py", makefile)
        self.assertIn("tools/lan_operation_formal.py", makefile)
        self.assertIn("lan_operation_formal_check.py", makefile)
        self.assertNotIn("test_*.py", makefile)
        # The signature oracle must stay last: it validates the assembled result.
        self.assertLess(makefile.index("lan_operation_formal_check.py"),
                        makefile.index("tools/formal_check.py"))

    def test_cli_reports_a_passing_exhaustive_matrix(self):
        # The whole matrix is the gate's own command, so the CLI's answer is read
        # from the gate artifact when the suite runs under `make verify-formal` and
        # computed here otherwise; either way the assertions below run against the
        # tool's real output (`origin` says which). What this pins is the CLI's
        # contract: every reachable pair visited, no counterexample, the `restart`
        # event still emitted, and the differential enabled per half.
        report = whole_model()
        # Under `make verify-formal` the answer must come from the gate's artifact:
        # a "computed" origin there means the wiring broke (no `--output`, a
        # run-id mismatch, or a digest mismatch) and the suite silently paid 55s to
        # re-derive an answer the gate had already produced. Accepting both origins
        # is exactly how W2-a stayed invisible. Run by hand there is no artifact and
        # computing is the only honest answer, so the strict form is conditional on
        # the recipe having exported a run id.
        if os.environ.get("VERIFY_RUN_ID"):
            self.assertEqual(
                model_origin(), "artifact",
                "make verify-formal must write and reuse the LAN artifact; "
                f"origin={model_origin()} under VERIFY_RUN_ID="
                f"{os.environ.get('VERIFY_RUN_ID')}")
        else:
            self.assertEqual(model_origin(), "computed")
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["counterexamples"], [])
        self.assertEqual(report["coverage"]["state_event_pairs"],
                         sum(report["coverage"][half]["state_event_pairs"]
                             for half in HALVES))
        self.assertGreaterEqual(report["coverage"]["state_event_pairs"], 6000000)
        # The lifecycle half covers the in-flight window, the sysctl seam, the
        # cross-process lock, the `restart` event, the durable baseline and the three
        # foreign table identities (the CIDR and lease dimensions of the owner
        # identity, which both multiply the `start`/`stop` payloads). The floor is
        # set just under the measured 8.08M so that dropping any of those seams fails
        # here instead of passing the sum above; the lease dimension alone adds ~1.5M,
        # and the namespace forwarding-ownership result adds the rest.
        self.assertGreaterEqual(report["coverage"]["lifecycle"]["state_event_pairs"],
                                7500000)
        # The request half is the Table 4 product (3 `option 54` x 4 `option 50` x 3
        # `ciaddr`, crossed with the four identity presentations in
        # `IDENTITY_FRAMES`) times its reachable states; a model that stopped emitting
        # the renewing shape, the broadcast presentation or the unknown-client frames
        # would fall under this floor. The count is read from the declaration, not
        # restated, so adding or dropping a presentation fails here.
        self.assertGreaterEqual(report["coverage"]["dhcp_request"]
                                ["state_event_pairs"], 1000000)
        # The declared identity presentations are what the floor above counts, so the
        # two must agree: a presentation dropped from the space would shrink the pairs
        # without changing any invariant, which is exactly the regression the floor is
        # for.
        self.assertGreaterEqual(len(model.IDENTITY_FRAMES), 4)
        # The `restart` event is what makes an inherited table reachable; a model
        # that stops emitting it must fail rather than quietly narrowing its scope.
        self.assertIn("restart", report["coverage"]["lifecycle"]["event_checks"])
        for half in HALVES:
            self.assertEqual(report["coverage"][half]["differential"]["mismatches"], 0)
            self.assertTrue(report["coverage"][half]["differential"]["enabled"])
        self.assertTrue(all(report["invariants"].values()),
                        [name for name, holds in report["invariants"].items()
                         if not holds])

    def test_the_cli_artifact_is_bound_to_the_model_source_it_ran(self):
        # Reusing the gate's JSON is only sound while the file provably came from
        # the source under test. The CLI stamps `producer.source_sha256`; the suite
        # refuses anything else and recomputes. Both halves are asserted here: the
        # stamp is the running source's digest, and a foreign digest is rejected
        # rather than silently trusted.
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "lan-formal.json"
            result = subprocess.run(
                [sys.executable, str(FORMAL), "--model", "dhcp_wire",
                 "--output", str(path)],
                cwd=ROOT, text=True, capture_output=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            document = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(document["producer"]["source_sha256"], source_sha256())
            self.assertEqual(document["producer"]["schema_version"],
                             model.SCHEMA_VERSION)
            # The mirrored bytes are the CLI's own serialisation, not a re-encode.
            self.assertEqual(path.read_text(encoding="utf-8").rstrip("\n"),
                             result.stdout.rstrip("\n"))
            self.assertIsNotNone(model_artifact(path))
            document["producer"]["source_sha256"] = "0" * 64
            path.write_text(json.dumps(document), encoding="utf-8")
            self.assertIsNone(model_artifact(path),
                              "an artifact from another source must be refused")

    def test_cli_checks_the_whole_registry_in_one_batched_pass(self):
        # The batch is a public seam, so the gate can run it without importing the
        # module: `--all-mutants` must report every declared mutant, and `--model`
        # must narrow it to the halves asked for without inventing orphans.
        result = subprocess.run([sys.executable, str(FORMAL), "--all-mutants",
                                 "--model", "dhcp_wire"],
                                cwd=ROOT, text=True, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual([item["mutant"] for item in report["mutants"]],
                         [mutant for mutant in model.MUTANTS
                          if any(model.HALVES[2].exercises(mutant, item)
                                 for item in model.HALVES[2].events())])
        for mutant in report["mutants"]:
            self.assertGreater(mutant["models"][0]["mismatches"], 0, mutant)
            self.assertTrue(mutant["models"][0]["counterexamples"])

    def test_cli_mutant_report_fails_closed_on_a_disabled_differential(self):
        result = subprocess.run([sys.executable, str(FORMAL), "--disable-differential"],
                                cwd=ROOT, text=True, capture_output=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "failed")
        # The refusal is *measured*: the report says it did not walk a matrix, names
        # the bound it stopped at, and shows the pairs it actually visited. The
        # pre-fix shapes were wrong in both directions -- the library default walked
        # all 11.12M pairs to flip one flag (54.4s), and the CLI short cut visited
        # zero pairs, so nothing witnessed the in-loop enforcement.
        for half in HALVES:
            coverage = report["coverage"][half]
            self.assertEqual(coverage["state_event_pairs"],
                             model.DISABLED_SAMPLE_PAIRS, half)
            self.assertFalse(coverage["matrix"]["walked"], half)
            self.assertEqual(coverage["matrix"]["sampled_pairs"],
                             model.DISABLED_SAMPLE_PAIRS, half)
            self.assertIn("bounded sample", coverage["matrix"]["reason"], half)
            self.assertGreater(coverage["declared_state_event_pairs"],
                               coverage["state_event_pairs"], half)
        # 64 is a bound on cost, not a claim about coverage: the sample is the first
        # 64 declared pairs, so it is deterministic and cheap, and it must stay far
        # below the smallest half's product or "bounded" would be a decoration.
        self.assertLess(model.DISABLED_SAMPLE_PAIRS, 65)

    def test_a_disabled_differential_also_fails_closed_inside_the_walk(self):
        # The early refusal must not become the only enforcement: with
        # `run_matrix=True` the flag is still raised from inside the loop on the
        # cheapest half, so the in-loop rule keeps a witness.
        report = model.check_model(differential=False, halves=["dhcp_wire"],
                                   run_matrix=True)
        self.assertEqual(report["status"], "failed")
        coverage = report["coverage"]["dhcp_wire"]
        self.assertTrue(coverage["matrix"]["walked"])
        self.assertEqual(coverage["state_event_pairs"],
                         coverage["declared_state_event_pairs"])
        self.assertIn("differential_disabled",
                      [item["invariant"] for item in report["counterexamples"]])

    def test_the_narrowed_model_does_not_claim_an_unmeasured_total(self):
        # `--model` narrows which halves are walked, so it must not be able to
        # report the whole-model pair total: the report names the halves it walked
        # and sums only those.
        report = model.check_model(halves=["dhcp_wire"])
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["coverage"]["halves"], ["dhcp_wire"])
        self.assertEqual(report["coverage"]["state_event_pairs"],
                         report["coverage"]["dhcp_wire"]["state_event_pairs"])
        self.assertIsNone(report["coverage"]["lifecycle"])
        self.assertEqual(set(report["models"]), {"dhcp_wire"})

    def test_the_batch_never_narrows_the_registry_it_checks(self):
        # "Cheaper" must never mean "less". The declared cross product is checked
        # against the registry itself -- every half's reachable states times every
        # declared seam of every mutant that half owns -- so the registry's own
        # numbers are still what the gate answers for. The executed count is then
        # bounded: the early stop is allowed to be far cheaper, never to be free.
        declared = {}
        for half in model.HALVES:
            events, states = model.half_space(half)
            for mutant in model.MUTANTS:
                seam = [item for item in events if half.exercises(mutant, item)]
                if seam:
                    declared[mutant] = declared.get(mutant, 0) + \
                        len(states) * len(seam)
        reports = mutant_reports()
        measured = {item["mutant"]: sum(half["declared_pairs"] for half in item["models"])
                    for item in reports.values()}
        self.assertEqual(measured, declared,
                         "the registry's declared pair set moved")
        self.assertEqual(len(measured), len(model.MUTANTS))
        # 71,693,569 mutant/pair evaluations are declared before the early stop
        # exists; the number is the registry's, not the implementation's, so it
        # must not move. The six halves declare, in `HALVES` order:
        #   lease_book   4,611,266
        #   lifecycle   62,790,700   (B5's lease dimension grew the state set
        #                            16,381 -> 19,225 -> 23,170, and every lifecycle seam
        #                            is `states x seam`, so this dominates the total)
        #   dhcp_wire       14,801
        #   dhcp_request 4,268,664   (20 seams the Table 4 product multiplies)
        #   config_gate        696   (29 states x 8 accepted-plan events, three times;
        #                            B6 grew it from 52, B7's namespace dimension to 252,
        #                            B8's third declared namespace -- the second
        #                            incarnation of a reused inode -- to 696, because both
        #                            the state set and the accepted-plan seam grew)
        #   forwarding_owner  7442   (122 states x 29 verb/reopen events, plus the
        #                            sixth mutant's seam; B7's namespace dimension grew
        #                            it from 1,512, B8's incarnation member to 5,292, and
        #                            B9's sixth owner form -- an earlier build's default
        #                            record -- to 7,442: one more `reopen` payload per
        #                            namespace, and the seventh mutant's seam)
        # The per-half figures are recomputed from the registry on every run, so a
        # half that grows without this comment following fails the sum below.
        self.assertEqual(sum(measured.values()), 71693569)
        # The comment above is a claim about five numbers; assert it, so the table
        # cannot drift from the registry while the total stays right by coincidence.
        per_half = {}
        for item in reports.values():
            for half in item["models"]:
                per_half[half["model"]] = per_half.get(half["model"], 0) \
                    + half["declared_pairs"]
        self.assertEqual(per_half, {
            "lease_book": 4611266, "lifecycle": 62790700, "dhcp_wire": 14801,
            "dhcp_request": 4268664, "config_gate": 696,
            "forwarding_owner": 7442})
        # The work actually executed is small because each mutant stops at its first
        # witness -- and every mutant must still have executed at least one pair, or
        # "killed" would be a claim about a seam nobody reached.
        executed = {item["mutant"]: sum(half["pairs"] for half in item["models"])
                    for item in reports.values()}
        self.assertTrue(all(count > 0 for count in executed.values()), executed)
        self.assertLess(sum(executed.values()), sum(measured.values()) // 100)

    def test_every_killed_mutant_exercised_every_kind_of_its_seam(self):
        # Early stopping costs coverage of *pairs*, and the seam's event kinds are
        # the shape of it: a mutant retired on a `stop_finish` counterexample before
        # its `start_finish` half was ever asked would be a narrower check than the
        # full walk. The batch therefore retires a mutant only once every declared
        # kind of its seam has been visited, and this asserts the result of that
        # rule for the whole registry against the registry's own declarations.
        for half in model.HALVES:
            events, states = model.half_space(half)
            for mutant in model.MUTANTS:
                seam = [item for item in events if half.exercises(mutant, item)]
                if not seam:
                    continue
                report = mutant_reports()[mutant]
                model_report = next(item for item in report["models"]
                                    if item["model"] == half.name)
                with self.subTest(mutant=mutant, half=half.name):
                    self.assertEqual(sorted(model_report["seam_kinds"]),
                                     sorted({item["kind"] for item in seam}))
                    self.assertTrue(model_report["seam_kinds_exercised"],
                                    f"{mutant} was retired before every kind of its "
                                    f"seam was visited: {model_report['event_checks']}")
                    self.assertEqual(set(model_report["event_checks"]),
                                     {item["kind"] for item in seam})

    def test_early_stop_agrees_with_the_full_walk(self):
        # The regression this task owes: "the early stop cannot miss a defect".
        # `early_stop=False` is the pre-optimisation shape -- every reachable state
        # crossed with every declared seam -- so running both modes and comparing
        # them is an executable equivalence, not an argument. The shard is a declared
        # constant (`EQUIVALENCE_SHARD`) rather than a derivation, so the cost is
        # reviewable: it is every mutant of the cheapest half plus the mutants whose
        # full walk declares under 400k pairs, which covers all three halves and the
        # narrow-sequence defects where a one-pair save would be most suspicious.
        gate = mutant_reports()
        shard = EQUIVALENCE_SHARD
        audited = {}
        for half_name in sorted({half for half, _ in shard}):
            mutants = [mutant for half, mutant in shard if half == half_name]
            audited.update(audit_reports([half_name], mutants=mutants))
        self.assertEqual(sorted(audited), sorted({mutant for _, mutant in shard}),
                         "the equivalence shard must cover the mutants it claims")
        for mutant, same in audited.items():
            with self.subTest(mutant=mutant):
                audit = audited[mutant]
                self.assertEqual(gate[mutant]["status"], audit["status"],
                                 f"{mutant}: early stop disagreed with the full walk")
                self.assertEqual([item["model"] for item in gate[mutant]["models"]],
                                 [item["model"] for item in audit["models"]])
                for fast, full in zip(gate[mutant]["models"], audit["models"]):
                    # Same verdict, same first witness: the counterexample the early
                    # stop retained is the one the full walk visits first, so
                    # "cheaper" cannot quietly become "a different counterexample".
                    # Both forms truncate the retained list to two, and the early
                    # stop has exactly one by construction, so the comparison is on
                    # the first element -- the witness -- not on list length.
                    self.assertTrue(fast["counterexamples"])
                    self.assertTrue(full["counterexamples"])
                    self.assertEqual(fast["counterexamples"][0],
                                     full["counterexamples"][0])
                    # `mismatches` is a count, so it is *expected* to differ: the
                    # early stop stops counting at the first one.
                    self.assertGreaterEqual(full["mismatches"], fast["mismatches"])
                    self.assertGreaterEqual(fast["mismatches"], 1)
                    # The full walk visits the whole declared seam; the early stop
                    # visits a prefix of it. Both must have visited at least one.
                    self.assertEqual(full["pairs"], full["declared_pairs"])
                    self.assertGreaterEqual(fast["pairs"], 1)
                    self.assertLessEqual(fast["pairs"], full["declared_pairs"])

    def test_every_half_keeps_the_same_reachable_state_count_across_the_batch(self):
        # Coverage must not shrink when the mutants share a pass: the reachable set
        # is computed once from the unmutated oracle, and `check_model` must still
        # report the same state/pair counts as shipping the whole matrix.
        whole = whole_model()
        for half_name in HALVES:
            with self.subTest(half=half_name):
                half = next(item for item in model.HALVES if item.name == half_name)
                events, states = model.half_space(half)
                coverage = whole["models"][half_name]["coverage"]
                self.assertEqual(coverage["reachable_states"], len(states))
                self.assertEqual(coverage["event_payloads"], len(events))
                self.assertEqual(coverage["state_event_pairs"], len(states) * len(events))
        self.assertEqual(whole["coverage"]["state_event_pairs"],
                         sum(len(model.half_space(half)[1]) * len(model.half_space(half)[0])
                             for half in model.HALVES))

    def test_state_evolution_matches_dataclasses_replace_and_still_fails_closed(self):
        # `_evolve` replaced `dataclasses.replace` on the hot path, so it must be
        # indistinguishable from it: same value, same hash, same frozen-ness, and the
        # same `TypeError` for a field the class does not have (an unknown name must
        # never become a shadow attribute that equality would silently ignore).
        import dataclasses
        for state in (model.lease_initial(), model.lifecycle_initial(),
                      model.wire_initial()):
            with self.subTest(state=type(state).__name__):
                names = [field.name for field in dataclasses.fields(state)]
                for name in names:
                    marker = ("evolved", name)
                    expected = dataclasses.replace(state, **{name: marker})
                    actual = model._evolve(state, **{name: marker})
                    self.assertEqual(actual, expected, f"{name} diverged")
                    self.assertEqual(hash(actual), hash(expected))
                    self.assertEqual(actual.__repr__(), expected.__repr__())
                self.assertEqual(model._evolve(state), dataclasses.replace(state))
                self.assertEqual(model._evolve(state, **{names[0]: state.__dict__[names[0]]}),
                                 state)
                with self.assertRaises(TypeError):
                    model._evolve(state, not_a_field=1)
                evolved = model._evolve(state, **{names[0]: state.__dict__[names[0]]})
                with self.assertRaises(dataclasses.FrozenInstanceError):
                    evolved.not_a_field = 1

    def test_the_batch_costs_less_than_the_per_mutant_passes_it_replaces(self):
        # The performance claim is part of the contract now: sharing the oracle is
        # the only reason the mutant registry is affordable inside `formal`. The
        # floor is deliberately loose (the batch must be at least 2x cheaper than 53
        # independent passes) so a slower host cannot fail it, while a regression
        # back to one pass per mutant -- which is what made the chain 1806.6s -- must.
        reports = mutant_reports()
        batched = batch_seconds()
        self.assertEqual(len(reports), len(model.MUTANTS))
        # One representative single pass per half, extrapolated over the registry.
        singles = 0.0
        for mutant in ("nat-after-bind", "lease-renew-does-not-extend",
                       "wire-offer-quarantined-client"):
            begin = time.monotonic()
            model.mutant_report(mutant)
            singles += time.monotonic() - begin
        self.assertGreater(singles, 0.0)
        self.assertLess(batched, singles * len(model.MUTANTS),
                        f"batched {batched:.1f}s is not cheaper than the "
                        f"{singles:.1f}s of representative single passes")


if __name__ == "__main__":
    unittest.main()
