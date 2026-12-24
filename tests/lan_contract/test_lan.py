"""LAN event contracts and negative controls; no CLI or shared artifacts."""
import unittest
from functools import cache
from dataclasses import replace as state_replace
from pathlib import Path

import lan_cases as model

ROOT = Path(__file__).resolve().parents[2]
HALVES = tuple(half.name for half in model.HALVES)


def lease(**fields):
    """One lease event; keeps the tests readable and typo-proof."""
    return {"kind": "lease_" + fields.pop("kind"), **fields}


def run_lifecycle(events):
    state = model.lifecycle_initial()
    for item in events:
        state = model.lifecycle_step(state, item)
    return state


@cache
def mutant_reports():
    return {report["mutant"]: report for report in model.mutant_reports()}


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
    """`service.rs` §6: ordering, failure domains, and the record protocol.

    Every expectation is written from the contract in `crates/loimi-core/src/lan`
    (`service.rs`, `backend.rs`, `forwarding.rs`, `runtime.rs`), not from the
    model's tables.
    """

    def started(self, **overrides):
        event = {"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
                 "cleanup": "ok"}
        event.update(overrides)
        return model.lifecycle_step(model.lifecycle_initial(), event)

    def stopped(self, **overrides):
        event = {"kind": "stop", "unbind": "ok", "remove": "ok"}
        event.update(overrides)
        return model.lifecycle_step(self.started(), event)

    # --- P0-4 ordering: sockets first, then NAT ----------------------------

    def test_start_binds_the_sockets_before_it_applies_nat(self):
        state = self.started()
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("running", "运行中", "lan_running"))
        self.assertEqual((state.forwarding, state.bound, state.book, state.lock),
                         ("1", True, True, "ours"))
        self.assertEqual((state.applies, state.binds), (1, 1))
        self.assertEqual((state.record_owner, state.baseline, state.owned),
                         ("ours", "0", True))
        self.assertEqual((state.nat, state.forwarding_claim),
                         ("owned", "us"))

    def test_a_bind_failure_owns_nothing_and_is_retryable(self):
        # P0-4: the sockets are reserved before any NAT write, so a DHCP port
        # collision is a fact about the host: no sysctl write, no record, no lease
        # book, and the guard is dropped so a retry needs no repair.
        state = self.started(bind="bind_failed")
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("stopped", "已停用", "bind_failed"))
        self.assertEqual((state.applies, state.binds, state.bound, state.book),
                         (0, 0, False, False))
        self.assertEqual((state.record_owner, state.baseline, state.owned,
                          state.forwarding),
                         ("absent", None, False, "0"))
        self.assertEqual(state.lock, "free", "a bind failure must not keep the guard")
        self.assertEqual(state.refusals, 1)

    def test_a_corrupt_lease_file_stops_the_start_before_any_bind(self):
        state = self.started(load="corrupt")
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("stopped", "已停用", "lease_corrupt"))
        self.assertEqual((state.applies, state.binds, state.bound, state.book),
                         (0, 0, False, False))
        self.assertEqual((state.lock, state.record_owner, state.baseline),
                         ("free", "absent", None))

    def test_a_capability_gap_is_refused_before_any_write(self):
        # A fact about the plan or host, decided while the phase is still Stopped:
        # nothing bound, applied or recorded, and the guard goes with the attempt.
        state = self.started(gap="nat_unavailable")
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("stopped", "已停用", "nat_unavailable"))
        self.assertEqual((state.applies, state.binds, state.bound, state.book),
                         (0, 0, False, False))
        self.assertEqual((state.lock, state.refusals), ("free", 0))

    def test_a_disabled_slice_creates_and_binds_nothing(self):
        state = self.started(load="disabled")
        self.assertEqual(state, model.lifecycle_initial())
        self.assertEqual((state.state_word, state.reason), ("已停用", "lan_disabled"))

    # --- P0-4 failure domains: DNS is its own ------------------------------

    def test_a_dns_bind_failure_keeps_the_slice_serving_without_a_resolver(self):
        # The DHCP socket bound and serves; only the resolver pair did not. The
        # word stays 运行中, the reason and the flag name the gap, and no recovery
        # debt is created: the slice still owns forwarding and the book.
        state = self.started(bind="dns_failed")
        self.assertEqual((state.phase, state.state_word), ("running", "运行中"))
        self.assertEqual(state.reason, "lan_running_dns_bind_failed")
        self.assertEqual((state.dns, state.dns_error), ("failed", True))
        self.assertEqual((state.bound, state.book, state.owned, state.forwarding),
                         (True, True, True, "1"))
        self.assertEqual(state.lock, "ours")

    def test_a_dns_bind_failure_is_cleared_by_stop(self):
        state = model.lifecycle_step(self.started(bind="dns_failed"),
                                     {"kind": "stop", "unbind": "ok",
                                      "remove": "ok"})
        self.assertEqual((state.phase, state.state_word), ("stopped", "已停用"))
        self.assertEqual((state.dns, state.dns_error), ("none", False))
        self.assertEqual(state.forwarding, "0", "the release still restores the baseline")

    def test_a_confirmed_cleanup_after_a_post_bind_failure_is_retryable(self):
        # `nat.apply` failed after the sockets bound. The unwind is confirmed, so
        # the slice returns to Stopped with the guard dropped and the baseline
        # restored: the retry needs no repair.
        for nat in ("readback", "activate"):
            with self.subTest(nat=nat):
                state = self.started(nat=nat)
                self.assertEqual((state.phase, state.state_word),
                                 ("stopped", "已停用"))
                self.assertEqual(state.reason,
                                 "nat_readback" if nat == "readback" else "nat_activate")
                self.assertEqual((state.lock, state.record_owner, state.baseline,
                                  state.owned, state.forwarding),
                                 ("free", "absent", None, False, "0"))
                self.assertEqual((state.applies, state.removes, state.unbinds),
                                 (1, 1, 1))

    def test_an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard(self):
        # The write may be live, so the record, baseline and guard are kept for the
        # retry that reuses them; a second gateway must not adopt the residue.
        state = self.started(nat="readback", cleanup="fail")
        self.assertEqual((state.phase, state.state_word, state.reason),
                         ("needs_recovery", "需恢复", "cleanup_unconfirmed"))
        self.assertEqual((state.lock, state.record_owner, state.baseline, state.owned),
                         ("ours", "ours", "0", True))
        self.assertEqual((state.forwarding, state.applied), ("1", True))

    # --- P0-5: the seven record forms --------------------------------------

    def test_a_live_foreign_owner_refuses_the_start_with_zero_writes(self):
        # The one record collision that still refuses. The sockets bound, so the
        # start unwinds them; no sysctl, record or baseline is written, and the
        # slice may not answer 已停用 over a namespace another slice owns.
        initial = model.lifecycle_initial(record_owner="foreign", forwarding="1")
        state = model.lifecycle_step(initial, {"kind": "start", "load": "ok",
                                               "nat": "ok", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual(state.record_owner, "foreign")
        self.assertEqual((state.forwarding, state.baseline, state.owned, state.applied),
                         ("1", None, False, False))
        self.assertEqual(state.phase, "stopped")
        self.assertEqual(state.stored_reason, "forwarding_foreign")
        self.assertEqual(state.state_word, "需恢复",
                         "a stopped slice over a live foreign owner is recovery")
        self.assertEqual(state.reason,
                         "nat_residual: forwarding_foreign; last=forwarding_foreign")
        self.assertEqual(state.lock, "free")
        self.assertEqual(state.refusals, 1)

    def test_an_unconfirmed_foreign_unwind_is_recovery_with_the_guard_kept(self):
        initial = model.lifecycle_initial(record_owner="foreign", forwarding="1")
        state = model.lifecycle_step(initial, {"kind": "start", "load": "ok",
                                               "nat": "ok", "bind": "ok",
                                               "cleanup": "fail"})
        self.assertEqual((state.phase, state.reason, state.lock),
                         ("needs_recovery", "cleanup_unconfirmed", "ours"))
        self.assertEqual((state.record_owner, state.baseline), ("foreign", None))

    def test_an_unprovable_record_does_not_block_the_start(self):
        # Evidence, not ownership: the slice serves DHCP/DNS, owns nothing, writes
        # nothing, and the observation reports the record as pending.
        for record in model.UNPROVABLE_RECORDS:
            with self.subTest(record=record):
                initial = model.lifecycle_initial(record_owner=record, forwarding="1")
                state = model.lifecycle_step(initial, {"kind": "start", "load": "ok",
                                                       "nat": "ok", "bind": "ok",
                                                       "cleanup": "ok"})
                self.assertEqual((state.phase, state.state_word),
                                 ("running", "运行中"))
                self.assertEqual((state.record_owner, state.baseline, state.owned,
                                  state.applied, state.forwarding),
                                 (record, None, False, False, "1"))
                self.assertEqual(state.nat, "pending")
                self.assertEqual(state.bound and state.book, True)
                self.assertEqual(state.lock, "ours")
                self.assertEqual(state.refusals, 0, "an unprovable record is not a refusal")

    def test_an_unprovable_record_does_not_make_a_stopped_slice_recovery(self):
        for record in model.UNPROVABLE_RECORDS:
            with self.subTest(record=record):
                state = model.lifecycle_initial(record_owner=record)
                self.assertEqual((state.phase, state.state_word),
                                 ("stopped", "已停用"))
                self.assertEqual(state.nat, "pending")
                self.assertEqual(state.reason, "lan_disabled")
                # A read reports the pending record and changes nothing.
                observed = model.lifecycle_step(state, {"kind": "status"})
                self.assertEqual((observed.state_word, observed.nat, observed.reason),
                                 ("已停用", "pending", "lan_disabled"))
                self.assertEqual(observed.record_owner, record)

    def test_a_stop_leaves_an_unprovable_record_exactly_as_found(self):
        for record in model.UNPROVABLE_RECORDS:
            with self.subTest(record=record):
                initial = model.lifecycle_initial(record_owner=record, forwarding="1")
                state = model.lifecycle_step(initial, {"kind": "stop", "unbind": "ok",
                                                       "remove": "ok"})
                self.assertEqual((state.record_owner, state.baseline, state.forwarding),
                                 (record, None, "1"))
                self.assertEqual(state.state_word, "已停用")

    def test_an_unreadable_sysctl_is_recovery_and_never_stopped(self):
        initial = model.lifecycle_initial(sysctl_ok=False, forwarding="1")
        self.assertEqual((initial.phase, initial.state_word), ("stopped", "需恢复"))
        self.assertEqual(initial.nat, "unreadable")
        self.assertEqual(initial.reason,
                         "nat_residual: forwarding_unreadable; last=lan_disabled")
        # A start whose pre-state cannot be read is refused. With no record of this
        # slice's own there is no restore write to confirm, so the unwind can still
        # land on Stopped; a record that owes a restore keeps the guard and the
        # record, because an unreadable pre-state is not proof there is nothing to
        # put back.
        state = model.lifecycle_step(initial, {"kind": "start", "load": "ok",
                                               "nat": "ok", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual((state.phase, state.state_word, state.lock),
                         ("stopped", "需恢复", "free"))
        self.assertEqual(state.stored_reason, "forwarding_unreadable")
        owing = model.lifecycle_step(self.inherited(sysctl_ok=False),
                                     {"kind": "start", "load": "ok",
                                      "nat": "ok", "bind": "ok",
                                      "cleanup": "ok"})
        self.assertEqual((owing.phase, owing.state_word, owing.lock),
                         ("needs_recovery", "需恢复", "ours"))
        self.assertEqual((owing.record_owner, owing.baseline),
                         ("ours", "0"), "the debt survives an unreadable pre-state")

    # --- the release -------------------------------------------------------

    def test_stop_unbinds_then_releases_and_restores_the_baseline(self):
        running = self.started()
        stopped = model.lifecycle_step(running, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual((stopped.bound, stopped.book, stopped.nat, stopped.owned),
                         (False, False, "absent", False))
        self.assertEqual((stopped.forwarding, stopped.baseline, stopped.record_owner),
                         ("0", None, "absent"))
        self.assertEqual((stopped.lock, stopped.removes, stopped.unbinds),
                         ("free", 1, 1))

    def test_a_stop_incomplete_is_recovery_and_never_stopped(self):
        running = self.started()
        for unbind, remove in (("ok", "fail"), ("stop_failed", "ok")):
            with self.subTest(unbind=unbind, remove=remove):
                failed = model.lifecycle_step(running, {"kind": "stop",
                                                        "unbind": unbind,
                                                        "remove": remove})
                self.assertEqual((failed.phase, failed.state_word),
                                 ("needs_recovery", "需恢复"))
                self.assertEqual(failed.reason, "lan_stop_incomplete")
                self.assertEqual(failed.lock, "ours")
                self.assertFalse(failed.bound)

    def test_a_stop_with_a_failed_nat_release_keeps_the_record(self):
        # The NAT half failed, so the restore never ran: the baseline and the record
        # it names survive for the retry that can finish them.
        failed = model.lifecycle_step(self.started(),
                                      {"kind": "stop", "unbind": "ok",
                                       "remove": "fail"})
        self.assertEqual((failed.record_owner, failed.baseline, failed.forwarding),
                         ("ours", "0", "1"))
        self.assertEqual((failed.owned, failed.applied), (True, True))

    def test_repeated_stop_is_idempotent(self):
        stopped = self.stopped()
        again = model.lifecycle_step(stopped, {"kind": "stop", "unbind": "ok",
                                               "remove": "ok"})
        self.assertEqual(again, stopped)
        self.assertEqual((again.unbinds, again.removes), (1, 1),
                         "a redundant stop must not release anything a second time")

    def test_start_twice_is_refused_without_a_second_apply(self):
        running = self.started()
        again = model.lifecycle_step(running, {"kind": "start", "load": "ok",
                                               "nat": "ok", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual(again.applies, 1, "NAT must not be applied a second time")
        self.assertEqual(again.binds, running.binds, "nothing is bound twice")
        self.assertEqual(again.refusals, running.refusals + 1,
                         "the refusal is counted, and only the counter moves")
        self.assertEqual(
            (again.phase, again.state_word, again.reason, again.nat, again.bound,
             again.book, again.removes, again.unbinds, again.lock),
            (running.phase, running.state_word, running.reason, running.nat,
             running.bound, running.book, running.removes, running.unbinds,
             running.lock))

    # --- status ------------------------------------------------------------

    def test_status_is_read_only_and_names_drift(self):
        running = self.started()
        observed = model.lifecycle_step(running, {"kind": "status"})
        self.assertEqual(observed, state_replace(running, reads=running.reads + 1),
                         "status must change nothing except its own read counter")
        drifted = model.lifecycle_step(
            model.lifecycle_step(running,
                                 {"kind": "external_forwarding", "value": "0"}),
            {"kind": "status"})
        self.assertEqual((drifted.state_word, drifted.reason),
                         ("需恢复", "nat_drift: nat_forwarding_drift"))
        self.assertEqual(drifted.phase, "running",
                         "status observes drift; it must not repair the phase")
        self.assertEqual(drifted.forwarding_claim, "none",
                         "the ownership claim dies with the value that justified it")

    def test_status_of_an_unreadable_sysctl_on_a_running_slice_is_drift(self):
        running = self.started()
        unreadable = model.lifecycle_step(running, {"kind": "sysctl_unreadable"})
        observed = model.lifecycle_step(unreadable, {"kind": "status"})
        self.assertEqual((observed.state_word, observed.reason),
                         ("需恢复", "nat_drift: forwarding_unreadable"))
        self.assertEqual(observed.nat, "unreadable")

    def test_status_of_an_unprovable_record_on_a_running_slice_stays_running(self):
        # P0-5: a running slice whose record is unprovable owns no forwarding to
        # have lost; the pending record is reported beside a 运行中 word.
        running = model.lifecycle_step(
            model.lifecycle_initial(record_owner="superseded"),
            {"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
             "cleanup": "ok"})
        observed = model.lifecycle_step(running, {"kind": "status"})
        self.assertEqual((observed.phase, observed.state_word),
                         ("running", "运行中"))
        self.assertEqual(observed.nat, "pending")
        self.assertEqual(observed.record_owner, "superseded")

    def test_forwarding_alone_never_proves_ownership(self):
        # `ip_forward` is 1 because something else enabled it; with no record the
        # standing state is 已停用, not 需恢复.
        enabled = model.lifecycle_step(model.lifecycle_initial(),
                                       {"kind": "external_forwarding", "value": "1"})
        self.assertEqual((enabled.forwarding, enabled.forwarding_claim),
                         ("1", "external"))
        self.assertEqual((enabled.state_word, enabled.reason),
                         ("已停用", "lan_disabled"))
        removed = model.lifecycle_step(enabled, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual(removed, enabled,
                         "a stop with no owned record must write no sysctl at all")

    # --- durable baseline and inherited ownership --------------------------

    def inherited(self, **overrides):
        """The durable state a dead predecessor leaves behind."""
        fields = {"record_owner": "ours", "baseline": "0", "forwarding": "1",
                  "owned": True}
        fields.update(overrides)
        return model.lifecycle_initial(**fields)

    def test_a_stopped_slice_that_still_owns_its_resource_is_recovery(self):
        state = self.inherited()
        self.assertEqual((state.phase, state.state_word), ("stopped", "需恢复"))
        self.assertEqual(state.nat, "owned")
        self.assertEqual(state.baseline, "0",
                         "the durable record survives the process that wrote it")

    def test_an_inherited_resource_is_released_by_the_stop_that_follows(self):
        inherited = self.inherited()
        stopped = model.lifecycle_step(inherited, {"kind": "stop", "unbind": "ok",
                                                   "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word, stopped.reason),
                         ("stopped", "已停用", "lan_stopped"))
        self.assertEqual((stopped.nat, stopped.removes), ("absent", 1),
                         "an inherited resource must actually be released")
        self.assertEqual(stopped.forwarding, "0",
                         "the recorded baseline is what goes back, not the observed 1")
        self.assertIsNone(stopped.baseline,
                          "the record ends with the ownership it described")

    def test_an_incomplete_release_of_an_inherited_resource_is_recovery(self):
        for remove in ("fail",):
            with self.subTest(remove=remove):
                state = model.lifecycle_step(
                    self.inherited(), {"kind": "stop", "unbind": "ok",
                                       "remove": remove})
                self.assertEqual(state.phase, "needs_recovery")
                self.assertEqual(state.state_word, "需恢复")
                self.assertEqual(state.nat, "owned")
                self.assertEqual(state.baseline, "0",
                                 "an unconfirmed release keeps the record it still owes")

    def test_a_restart_keeps_the_durable_record_and_drops_every_process_claim(self):
        running = self.started()
        self.assertEqual((running.phase, running.baseline, running.lock),
                         ("running", "0", "ours"))
        restarted = model.lifecycle_step(running, {"kind": "restart", "record": "ours",
                                                   "forwarding": "1",
                                                   "sysctl_ok": True, "owned": True})
        self.assertEqual((restarted.phase, restarted.state_word),
                         ("stopped", "需恢复"),
                         "the inherited resource belongs to nobody running")
        self.assertEqual((restarted.bound, restarted.book, restarted.lock,
                          restarted.applies, restarted.binds),
                         (False, False, "free", 0, 0),
                         "sockets, the book and the kernel-dropped flock do not survive")
        self.assertEqual(restarted.baseline, "0",
                         "the file is the one thing a restart keeps")
        self.assertEqual(restarted.forwarding_claim, "external",
                         "the dead process's claim does not survive it")

    def test_the_baseline_is_written_by_the_first_forwarding_write_only(self):
        # A retry observes the `1` the previous attempt left behind. Recording that
        # `1` would make the eventual release enable forwarding instead of restoring
        # what the lineage found -- so first write wins.
        parked = self.started(nat="readback", cleanup="fail")
        self.assertEqual((parked.baseline, parked.forwarding),
                         ("0", "1"))
        retried = model.lifecycle_step(parked, {"kind": "start", "load": "ok",
                                                "nat": "ok", "bind": "ok",
                                                "cleanup": "ok"})
        self.assertEqual(retried.phase, "running")
        self.assertEqual(retried.baseline, "0",
                         "the retry observed 1 but must not overwrite the record")
        self.assertEqual(retried.lock_acquires, parked.lock_acquires,
                         "the retry reuses the parked guard")
        released = model.lifecycle_step(retried, {"kind": "stop", "unbind": "ok",
                                                  "remove": "ok"})
        self.assertEqual(released.forwarding, "0",
                         "the release restores the durable record, not the observed 1")

    def test_a_confirmed_unwind_restores_the_recorded_baseline(self):
        # A retry whose apply fails and whose cleanup is confirmed must put back what
        # the lineage found, not the `1` it read at the top of the attempt.
        parked = self.started(nat="readback", cleanup="fail")
        rolled = model.lifecycle_step(parked, {"kind": "start", "load": "ok",
                                               "nat": "readback", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual(rolled.forwarding, "0",
                         "the recorded baseline wins over the value this attempt read")
        self.assertEqual((rolled.phase, rolled.baseline, rolled.record_owner),
                         ("stopped", None, "absent"))

    def test_a_pending_baseline_is_recovery_and_is_released_by_stop(self):
        # The datapath is gone while the sysctl this lineage enabled may still be
        # on: only the record says which value belongs back. 已停用 would hide it.
        pending = model.lifecycle_initial(record_owner="ours", baseline="0",
                                          forwarding="1", owned=False)
        self.assertEqual((pending.phase, pending.state_word), ("stopped", "需恢复"))
        self.assertEqual(pending.reason,
                         "nat_residual: forwarding_restore_pending; last=lan_disabled")
        stopped = model.lifecycle_step(pending, {"kind": "stop", "unbind": "ok",
                                                 "remove": "ok"})
        self.assertEqual((stopped.phase, stopped.state_word), ("stopped", "已停用"))
        self.assertEqual(stopped.forwarding, "0")
        self.assertIsNone(stopped.baseline)

    def test_a_pending_baseline_survives_a_failing_stop(self):
        pending = model.lifecycle_initial(record_owner="ours", baseline="0",
                                          forwarding="1", owned=False)
        failed = model.lifecycle_step(pending, {"kind": "stop", "unbind": "ok",
                                                "remove": "fail"})
        self.assertEqual((failed.phase, failed.state_word),
                         ("needs_recovery", "需恢复"))
        self.assertEqual(failed.baseline, "0",
                         "the debt survives a stop that could not confirm it")
        self.assertEqual(failed.forwarding, "1",
                         "nothing was written back, so the sysctl is untouched")

    def test_a_stopped_slice_never_reports_stopped_over_an_owed_baseline(self):
        events, states = model.half_space(model.HALVES[1])
        debt = [state for state in states
                if state.phase == "stopped" and state.record_owner == "ours"
                and state.baseline is not None]
        self.assertTrue(debt, "no stopped slice is modelled still owing a baseline")
        self.assertTrue(all(state.state_word == "需恢复" for state in debt),
                        "a pending record must never be reported 已停用")
        self.assertTrue(any(state.reason ==
                            "nat_residual: forwarding_restore_pending; last=lan_disabled"
                            for state in states),
                        "the M9 reason must be reachable, not just declared")
        self.assertFalse([state for state in states
                          if state.state_word == "已停用" and state.phase == "stopped"
                          and state.baseline is not None])

    # --- in-flight phases --------------------------------------------------

    def test_a_second_start_inside_the_in_flight_window_is_refused(self):
        begun = model.lifecycle_step(model.lifecycle_initial(),
                                     {"kind": "start_begin", "load": "ok"})
        self.assertEqual((begun.phase, begun.state_word), ("starting", "需恢复"),
                         "Phase::state() maps Starting to 需恢复, never 已停用")
        self.assertEqual((begun.applies, begun.binds, begun.bound, begun.book),
                         (0, 0, False, False),
                         "the entry owns nothing yet")
        for event in ({"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
                       "cleanup": "ok"},
                      {"kind": "start_begin", "load": "ok"}):
            with self.subTest(event=event["kind"]):
                refused = model.lifecycle_step(begun, event)
                self.assertEqual(refused.refusals, begun.refusals + 1, refused)
                self.assertEqual(model.lifecycle_invariants(begun, event, refused), [],
                                 "a refused call has no effects to complain about")
                for field in ("phase", "state_word", "reason", "nat", "bound",
                              "book", "applies", "removes", "binds", "unbinds",
                              "forwarding", "forwarding_claim"):
                    self.assertEqual(getattr(refused, field), getattr(begun, field),
                                     field)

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

    def test_a_start_that_arrives_while_stopping_is_refused(self):
        stopping = model.lifecycle_step(self.started(), {"kind": "stop_begin"})
        refused = model.lifecycle_step(stopping, {"kind": "start", "load": "ok",
                                                  "nat": "ok", "bind": "ok",
                                                  "cleanup": "ok"})
        self.assertEqual(refused.refusals, stopping.refusals + 1)
        self.assertEqual((refused.phase, refused.bound, refused.applies),
                         ("stopping", stopping.bound, stopping.applies))

    # --- cross-process LeaseLock (`lock.rs`) -------------------------------

    def test_a_second_owner_is_refused_with_zero_side_effects(self):
        holder = model.lifecycle_step(model.lifecycle_initial(),
                                      {"kind": "lock_holder_appears"})
        self.assertEqual(holder.lock, "other", "another description holds the flock")
        for load, nat, bind, cleanup in (("ok", "ok", "ok", "ok"),
                                         ("ok", "ok", "bind_failed", "ok"),
                                         ("corrupt", "ok", "ok", "ok")):
            with self.subTest(load=load, bind=bind):
                item = {"kind": "start", "load": load, "nat": nat, "bind": bind,
                        "cleanup": cleanup}
                refused = model.lifecycle_step(holder, item)
                self.assertEqual(refused.lock_refusals, holder.lock_refusals + 1)
                self.assertTrue(refused.lock_refused, "the refusal must be named")
                self.assertEqual(refused.lock, "other",
                                 "the refused attempt must not seize the guard")
                for field in ("nat", "forwarding", "forwarding_claim", "applies",
                              "binds", "bound", "book", "removes"):
                    self.assertEqual(getattr(refused, field),
                                     getattr(holder, field), field)
                self.assertEqual(refused.state_word, "已停用",
                                 "a refusal is not a failure of this slice")
                self.assertEqual(refused.stored_reason, "lan_already_running")

    def test_the_slice_can_start_once_the_holder_exits(self):
        holder = model.lifecycle_step(model.lifecycle_initial(),
                                      {"kind": "lock_holder_appears"})
        freed = model.lifecycle_step(holder, {"kind": "lock_holder_exits"})
        self.assertEqual(freed.lock, "free")
        started = model.lifecycle_step(freed, {"kind": "start", "load": "ok",
                                               "nat": "ok", "bind": "ok",
                                               "cleanup": "ok"})
        self.assertEqual(started.state_word, "运行中")
        self.assertEqual(started.lock, "ours")

    def test_an_unopenable_lock_file_is_not_a_competing_gateway(self):
        refused = model.lifecycle_step(model.lifecycle_initial(), {
            "kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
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
        incomplete = model.lifecycle_step(running, {"kind": "stop", "unbind": "ok",
                                                    "remove": "fail"})
        self.assertEqual(incomplete.phase, "needs_recovery")
        self.assertEqual(incomplete.lock, "ours",
                         "an unconfirmed release keeps the guard")
        self.assertEqual(incomplete.nat, "owned")

    def test_a_failed_start_that_unwound_everything_releases_the_lock(self):
        unwound = self.started(bind="bind_failed")
        self.assertEqual((unwound.phase, unwound.lock), ("stopped", "free"))
        retained = self.started(nat="readback", cleanup="fail")
        self.assertEqual((retained.nat, retained.lock), ("owned", "ours"))

    def test_a_parked_guard_is_reused_by_the_retry_not_refused(self):
        parked = self.started(nat="readback", cleanup="fail")
        self.assertEqual((parked.lock, parked.phase), ("ours", "needs_recovery"))
        retried = model.lifecycle_step(parked, {"kind": "start", "load": "ok",
                                                "nat": "readback", "bind": "ok",
                                                "cleanup": "ok"})
        self.assertEqual(retried.lock_refusals, parked.lock_refusals,
                         "the retry must not be refused by its own guard")
        self.assertEqual(retried.applies, parked.applies + 1,
                         "the retry reached the apply instead of being locked out")
        self.assertEqual(retried.lock_acquires, parked.lock_acquires,
                         "the parked guard is reused, not acquired again")
        self.assertEqual(retried.lock, "free",
                         "this time the unwind was confirmed, so the guard goes")

    def test_the_lock_invariants_and_states_are_reachable(self):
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
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    # --- the P0-4/P0-5 rule groups -----------------------------------------

    def test_the_ordering_and_failure_domain_mutants_are_killed(self):
        for mutant in ("nat-before-bind", "bind-failure-keeps-lock",
                       "bind-failure-owns-state", "bind-failure-enters-recovery",
                       "corrupt-book-enters-recovery",
                       "confirmed-cleanup-reported-recovery",
                       "unconfirmed-cleanup-reported-stopped",
                       "failure-reported-running", "unreadable-reported-clean"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_record_mutants_are_killed(self):
        for mutant in ("foreign-record-adopted", "foreign-start-proceeds",
                       "unprovable-record-blocks-start", "unprovable-record-adopted",
                       "unprovable-record-reported-recovery",
                       "unprovable-record-deleted-by-stop",
                       "foreign-record-deleted-by-stop",
                       "stop-rewrites-unowned-forwarding"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_baseline_and_inherited_ownership_mutants_are_killed(self):
        for mutant in ("baseline-overwritten-by-adoption",
                       "baseline-restore-from-transient-observation",
                       "baseline-kept-after-release",
                       "restart-claims-stopped-while-owning",
                       "stopped-owned-baseline-reported-stopped",
                       "stopped-foreign-reported-stopped",
                       "stop-claims-stopped-while-owning",
                       "stop-skips-nat-release", "stop-duplicate-effects"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_phase_and_status_mutants_are_killed(self):
        for mutant in ("start-twice-second-apply",
                       "in-flight-start-during", "in-flight-stop-during",
                       "in-flight-reported-running", "status-writes-phase",
                       "status-claims-running-on-disabled",
                       "external-forwarding-claimed"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_baseline_and_inherited_ownership_rules_are_reachable(self):
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.baseline for state in states},
                         set(model.BASELINE_VALUES),
                         "every baseline value, including the absent record, is reachable")
        self.assertTrue(any(state.phase == "stopped" and state.owned
                            for state in states),
                        "no reachable state models an inherited, unreleased resource")
        self.assertTrue(all(state.state_word == "需恢复" for state in states
                            if state.phase == "stopped" and state.owned),
                        "an inherited resource must never be reported 已停用")
        self.assertTrue(any(state.phase == "stopped" and state.baseline is not None
                            for state in states),
                        "no stopped slice is modelled still owing a recorded baseline")
        self.assertTrue(any(state.phase == "running" and state.owned
                            and state.baseline is not None for state in states),
                        "no running slice is modelled recording the baseline it wrote")

    def test_the_record_forms_and_observations_are_all_reachable(self):
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.record_owner for state in states},
                         set(model.RECORD_OWNERS),
                         "every record form must be reachable")
        self.assertEqual({state.nat for state in states},
                         {"owned", "absent", "unreadable", "foreign", "pending"},
                         "every observation word must be reachable")
        self.assertTrue(any(state.phase == "running" and state.nat == "pending"
                            for state in states),
                        "no running slice is modelled over an unprovable record")
        self.assertTrue(any(state.phase == "stopped" and state.nat == "foreign"
                            for state in states),
                        "no stopped slice is modelled over a live foreign owner")

    def test_the_in_flight_phases_and_claims_are_all_reachable(self):
        events, states = model.half_space(model.HALVES[1])
        self.assertEqual({state.phase for state in states},
                         set(model.INTERNAL_PHASES))
        self.assertEqual({state.forwarding_claim for state in states},
                         {"none", "us", "external"})
        self.assertTrue(any(state.refusals for state in states),
                        "no reachable state records a refused call")
        self.assertEqual({state.state_word for state in states}, set(model.STATES),
                         "status words stay inside the closed §R3 set")
        self.assertEqual({state.sysctl_ok for state in states}, {True, False},
                         "both a readable and an unreadable sysctl are reachable")

    def test_the_lease_identity_is_a_stable_construction(self):
        identity = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "identity.rs")
        self.assertTrue(identity.exists(),
                        "the lease digest must live in the non-feature-gated module")
        digest = identity.read_text(encoding="utf-8")
        self.assertIn("FNV_OFFSET_BASIS", digest,
                      "a process-random seed or `DefaultHasher` is not a stable identity")
        self.assertIn("lease_digest", digest)
        self.assertIn("LEASE_DIGEST_DIGITS", digest)
        modules = (ROOT / "crates" / "loimi-core" / "src" / "lan" / "mod.rs").read_text(
            encoding="utf-8")
        self.assertIn("lease_digest", modules)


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
        # The contract of the fixed defect, checked over every reachable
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
        source = Path(model.__file__).read_text(encoding="utf-8")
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
            report = model.check_model(halves=["dhcp_request"],
                                       event_filter=lambda _, item: item["kind"] == "advance")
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
        produced = set()
        for state in states:
            for item in events:
                produced.add(model.request_step(state, item))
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

        report = model.check_half(
            state_replace(half, step=diverging),
            event_filter=lambda item: item.get("channel") == "broadcast")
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
    recorded pre-state, that a release restores and ends it, and that every non-owner
    is either refused by name (a live foreign owner) or reported as evidence (the four
    unprovable forms).
    """

    def half(self):
        return next(item for item in model.HALVES
                    if item.name == "forwarding_owner")

    def test_every_observed_form_is_reachable(self):
        # A rule over a form no state carries is vacuously true, which is how a
        # "handled" branch stays dead. The `reopen` event is what makes the non-owner
        # forms reachable, exactly as a real fresh process discovers them.
        events, states = model.half_space(self.half())
        self.assertEqual({model._observe_form(state) for state in states},
                         set(model.OBSERVED_FORMS),
                         "every observed form must be reachable")
        self.assertEqual({state.record for state in states}, set(model.OWNERS))

    def test_a_non_owner_is_never_mutated_and_names_its_form(self):
        # Every non-owner form leaves the record exactly as found and names itself.
        # The live foreign owner refuses; the four unprovable forms are reported
        # pending instead -- a refusal there would be a different contract.
        for form, word in model.REFUSAL_WORDS.items():
            record = "ours" if form == "foreign_namespace" else form
            netns = "incarnation" if form == "foreign_namespace" else "ours"
            with self.subTest(form=form):
                state = model.ownership_initial(record=record, netns=netns)
                for kind in model.OWNERSHIP_VERBS:
                    after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                    self.assertEqual(after.reason, word, f"{kind} on a {form} record")
                    self.assertEqual(
                        (after.baseline, after.applied, after.record),
                        (state.baseline, state.applied, state.record),
                        f"{kind} mutated a record this slice does not own")
                    self.assertEqual(after.mutation, "none",
                                     f"{kind} mutated a {form} record")
                    if form == "foreign":
                        expected = {"status": "foreign", "release": "left"}.get(
                            kind, "refused")
                        self.assertEqual(after.verdict, expected, f"{kind} on foreign")
                    else:
                        expected = {"status": "debt" if form == "superseded"
                                    else "pending",
                                    "release": "left"}.get(kind, "pending")
                        self.assertEqual(after.verdict, expected, f"{kind} on {form}")

    def test_the_first_observation_wins_over_a_retry(self):
        state = model.ownership_initial(baseline="0", applied=True)
        retried = model.ownership_step(state, {"kind": "reserve", "observe": "1"})
        self.assertEqual(retried.baseline, "0",
                         "a retry must not overwrite the recorded pre-state")

    def test_a_release_restores_the_recorded_value_and_ends_the_record(self):
        state = model.ownership_initial(baseline="0", applied=True)
        released = model.ownership_step(state, {"kind": "release", "observe": "1"})
        self.assertIsNone(released.baseline, "the record must end with the release")
        self.assertEqual(released.record, "absent")
        self.assertEqual(released.mutation, "restored",
                         "an applied record owes a restore, not a bare delete")
        self.assertEqual(released.forwarding, "0")
        # A reserved-but-unwritten record owes nothing: there was no write to undo, so
        # the record is dropped rather than "restored" to its own value.
        unwritten = model.ownership_initial(baseline="0", applied=False)
        self.assertEqual(
            model.ownership_step(unwritten, {"kind": "release", "observe": "0"}).mutation,
            "cleared")

    def test_a_write_without_a_recorded_pre_state_is_refused(self):
        state = model.ownership_initial(record="absent", baseline=None, applied=False)
        after = model.ownership_step(state, {"kind": "write", "observe": "0"})
        self.assertEqual(after.mutation, "none")
        self.assertEqual(after.verdict, "refused")
        self.assertEqual(after.reason, model.NO_BASELINE)

    def test_the_record_survives_a_crash_and_the_next_process_takes_over(self):
        state = model.ownership_initial(baseline="0", applied=True)
        crashed = model.ownership_step(state, {"kind": "crash"})
        self.assertEqual((crashed.record, crashed.baseline, crashed.applied,
                          crashed.forwarding),
                         (state.record, state.baseline, state.applied,
                          state.forwarding),
                         "a crash must not lose the recorded pre-state")
        retried = model.ownership_step(crashed, {"kind": "reserve", "observe": "1"})
        self.assertEqual(retried.baseline, "0",
                         "the successor records the lineage's pre-state, not its own")

    def test_the_ownership_mutants_are_killed(self):
        for mutant in ("owner-identity-ignored", "foreign-record-adopted",
                       "baseline-overwritten-by-retry", "release-keeps-record",
                       "unprovable-record-adopted", "unprovable-record-deleted",
                       "unprovable-record-refused-by-status"):
            with self.subTest(mutant=mutant):
                report = killed(mutant)
                self.assertEqual(report["status"], "passed", report)
                self.assertGreater(report["models"][0]["mismatches"], 0,
                                   "the mutant produced no differential mismatch")

    def test_the_record_belongs_to_a_namespace_not_a_path(self):
        """B7: the record's identity is a network namespace.

        `/run` is not namespaced, so a record keyed by a path is shared by every
        namespace that can reach it. Two things follow, and both are checked here:
        a record from another namespace is never mutated, and the word is not
        `forwarding_foreign` -- the operator's next step differs.
        """
        events, states = model.half_space(self.half())
        self.assertEqual({state.netns for state in states}, set(model.NAMESPACES),
                         "every namespace form must be reachable")
        self.assertNotEqual(model.FOREIGN_NAMESPACE, model.FOREIGN_FORWARDING)
        for netns in ("other", "boot"):
            with self.subTest(netns=netns):
                state = model.ownership_initial(netns=netns)
                for kind in model.OWNERSHIP_VERBS:
                    after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                    self.assertEqual(after.reason, model.FOREIGN_NAMESPACE,
                                     f"{kind} on a {netns} record")
                    self.assertEqual(
                        (after.baseline, after.applied, after.record, after.netns),
                        (state.baseline, state.applied, state.record, state.netns),
                        f"{kind} mutated a record from another namespace")
                    self.assertEqual(after.mutation, "none")
        # The ordering that makes the word right: a record that is *both* another
        # slice's and another namespace's reports the namespace, because that is the
        # dimension the operator must fix first.
        both = model.ownership_initial(record="foreign", netns="other")
        after = model.ownership_step(both, {"kind": "reserve", "observe": "1"})
        self.assertEqual(after.reason, model.FOREIGN_NAMESPACE,
                         "the namespace is compared before the owner")

    def test_the_namespace_mutant_is_killed_with_a_witness(self):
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
        `4026532924` while their `SO_NETNS_COOKIE` values differ. The record the dead
        incarnation left behind names the *live* one's inode and boot -- which is why
        the form is the one that defeated B7.
        """
        events, states = model.half_space(self.half())
        self.assertEqual({state.netns for state in states}, set(model.NAMESPACES),
                         "every namespace form must be reachable, including B8's")
        self.assertIn("incarnation", model.NAMESPACES)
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
                self.assertEqual(after.reason, model.FOREIGN_NAMESPACE)
                self.assertEqual(
                    (after.baseline, after.applied, after.record, after.netns),
                    (state.baseline, state.applied, state.record, state.netns),
                    f"{kind} adopted a record from another incarnation of this inode")
                self.assertEqual(after.mutation, "none")

    def test_the_incarnation_mutant_is_killed_with_its_own_invariant(self):
        report = killed("reused-inode-adopted")
        self.assertEqual(report["status"], "passed", report)
        self.assertGreater(report["models"][0]["mismatches"], 0)
        self.assertEqual([item["model"] for item in report["models"]],
                         ["forwarding_owner"])
        caught = {item["invariant"]
                  for item in report["models"][0]["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)
        # The gate stops at the mutant's first witness, so the *new* rule is pinned on
        # its own successor as well -- the same shape the B6 and B7 rules are pinned
        # with. Nothing in the differential is consulted there.
        state = model.ownership_initial(netns="incarnation")
        item = {"kind": "reserve", "observe": "1"}
        mutated = model.ownership_step(state, item,
                                       mutants=("reused-inode-adopted",))
        self.assertEqual(mutated.writes, 1, "the mutant did adopt the record")
        self.assertEqual(mutated.reason, "none")
        self.assertIn("the_namespace_is_checked_before_the_owner",
                      model.ownership_invariants(state, item, mutated),
                      "the rule fires on the form the call met")
        honest = model.ownership_step(state, item)
        self.assertEqual(model.ownership_invariants(state, item, honest), [])
        self.assertEqual(honest.reason, model.FOREIGN_NAMESPACE)
        self.assertEqual(honest.writes, 0)

    def test_a_superseded_record_is_a_debt_not_an_absence(self):
        """B9 (M-b): an earlier build's default record is invisible, not absent.

        B7 wrote `forwarding-<inode>.toml`; B8 writes `forwarding-<inode>-<cookie>.toml`.
        The old file is therefore not merely unreadable -- this build never opens it, so
        its own derived name reads as "no record" while the baseline the old file
        carries is still the value on the sysctl.
        """
        events, states = model.half_space(self.half())
        self.assertIn("superseded", {state.record for state in states},
                      "the form must be reachable or the rules over it are vacuous")
        for kind in model.OWNERSHIP_VERBS:
            with self.subTest(kind=kind):
                state = model.ownership_initial(record="superseded")
                after = model.ownership_step(state, {"kind": kind, "observe": "1"})
                self.assertEqual(after.mutation, "none",
                                 f"{kind} mutated an earlier build's record")
                self.assertEqual(
                    (after.baseline, after.applied, after.record),
                    (state.baseline, state.applied, state.record),
                    f"{kind} adopted an earlier build's record")
                if kind == "status":
                    # The read is where the defect is quietest: answering `absent` here
                    # is what tells an operator nothing is there while a `1` the
                    # previous build wrote is still on the sysctl.
                    self.assertEqual(after.verdict, "debt")
                    self.assertEqual(after.reason, model.NO_NAMESPACE)
                else:
                    self.assertEqual(after.verdict, "left" if kind == "release"
                                     else "pending")
                    self.assertEqual(after.reason, model.NO_NAMESPACE)

    def test_the_superseded_mutant_is_killed_with_its_own_invariant(self):
        report = killed("superseded-record-treated-as-absent")
        self.assertEqual(report["status"], "passed", report)
        self.assertGreater(report["models"][0]["mismatches"], 0)
        self.assertEqual([item["model"] for item in report["models"]],
                         ["forwarding_owner"])
        caught = {item["invariant"]
                  for item in report["models"][0]["counterexamples"]}
        self.assertIn("model_matches_independent_oracle", caught)
        state = model.ownership_initial(record="superseded")
        reserve = {"kind": "reserve", "observe": "1"}
        mutated = model.ownership_step(
            state, reserve, mutants=("superseded-record-treated-as-absent",))
        self.assertEqual(mutated.mutation, "written", "the mutant did adopt it")
        self.assertIn("a_superseded_record_is_never_adopted",
                      model.ownership_invariants(state, reserve, mutated))
        read = {"kind": "status", "observe": "1"}
        misread = model.ownership_step(
            state, read, mutants=("superseded-record-treated-as-absent",))
        self.assertEqual(misread.verdict, "proceed", "the mutant did misread it")
        self.assertIn("a_superseded_record_is_a_debt_not_an_absence",
                      model.ownership_invariants(state, read, misread))
        honest = model.ownership_step(state, reserve)
        self.assertEqual(model.ownership_invariants(state, reserve, honest), [])
        self.assertEqual(honest.mutation, "none")
        self.assertEqual(honest.reason, model.NO_NAMESPACE)
        honest_read = model.ownership_step(state, read)
        self.assertEqual(model.ownership_invariants(state, read, honest_read), [])
        self.assertEqual(honest_read.verdict, "debt")

    def test_the_superseded_word_is_the_incarnation_word_not_a_new_one(self):
        # The classification decision, stated where it can be checked: the form
        # reuses `forwarding_state_no_namespace` instead of declaring a fifth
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
        # ... and it is mapped into the lifecycle's vocabulary as pending evidence,
        # not as a refusal: P0-5 made the unprovable forms non-blocking.
        self.assertEqual(model.REFUSAL_OUTCOMES[model.NO_NAMESPACE],
                         model.PENDING_OUTCOME)

    def test_the_two_halves_are_closed_over_one_vocabulary(self):
        # The closure contract the split must keep. Every word this half can produce
        # is a value the lifecycle half's vocabulary contains, so a word cannot be
        # invented here that the caller has no vocabulary for.
        events, states = model.half_space(self.half())
        produced = {state.reason for state in states} - {"none"}
        for state in states:
            for item in events:
                produced.add(model.ownership_oracle(state, item).reason)
        produced.discard("none")
        # `forwarding_state` is the protocol refusal for a write with no recorded
        # pre-state: `start` reserves the baseline first, so it never reaches the
        # lifecycle's vocabulary and is not part of the closure relation.
        self.assertIn(model.NO_BASELINE, produced)
        produced.discard(model.NO_BASELINE)
        self.assertEqual(produced, set(model.REFUSAL_WORDS.values()),
                         "every word this half produces must be a declared one")
        self.assertEqual(set(model.REFUSAL_OUTCOMES), produced,
                         "every word this half produces must be mapped")
        self.assertEqual(model.REFUSAL_OUTCOMES[model.FOREIGN_FORWARDING],
                         model.FOREIGN_FORWARDING,
                         "a live foreign owner is the refusal the lifecycle carries")
        for word, outcome in model.REFUSAL_OUTCOMES.items():
            with self.subTest(word=word):
                self.assertIn(outcome, model.STATES + (model.FOREIGN_FORWARDING,
                                                       model.PENDING_OUTCOME),
                              f"{word} maps outside the lifecycle vocabulary")
        self.assertIn(model.FOREIGN_FORWARDING, model.RECORD_WORDS.values())
        self.assertIn(model.PENDING_OUTCOME, model.OBSERVATION_REASONS)
        # ... and the lifecycle's abstract refusal can only come from a live foreign
        # owner: no other form produces `forwarding_foreign`.
        self.assertEqual(model.REFUSAL_WORDS["foreign"], model.FOREIGN_FORWARDING)
        self.assertNotIn("foreign", model.UNPROVABLE_RECORDS)
        ours = model.ownership_initial(record="ours")
        for item in events:
            self.assertNotEqual(model.ownership_oracle(ours, item).reason,
                                model.FOREIGN_FORWARDING,
                                "an owner never reports forwarding_foreign")


class ConfigGateTests(unittest.TestCase):
    """`config.rs` `lan.lease-path`: the spelling is the slice's identity (B6).

    The expected values below are written from the contract, not from the model's
    tables: an enabled `lan` section must name an absolute lease file, because the
    cross-process lock (`<lease_path>.lock`) and the resource owner comment digest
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
        B7 is the same shape one resource over: with no `lan.forwarding-state-path`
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
        # §4.3: `NatController::status` reports 需恢复/nat_forwarding_drift for "our
        # record + `ip_forward` off", and `service.rs` re-words it to
        # 需恢复/`nat_drift: …`. The model used to answer 运行中/`lan_running` for the
        # same observation. The pair is reachable, so this is a witness, not a
        # hypothetical: build the state from a start and an external write.
        state = run_lifecycle([
            {"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
             "cleanup": "ok"},
            {"kind": "external_forwarding", "value": "0"},
        ])
        self.assertEqual((state.phase, state.owned, state.forwarding),
                         ("running", True, "0"))
        observed = model.lifecycle_step(state, {"kind": "status"})
        self.assertEqual(observed.state_word, "需恢复",
                         "a running slice whose forwarding is off is not 运行中")
        self.assertEqual(observed.reason, "nat_drift: nat_forwarding_drift")
        self.assertEqual(observed.forwarding_claim, "none",
                         "the ownership claim dies with the value that justified it")
        self.assertEqual(model.lifecycle_oracle(
            state, {"kind": "status"}), observed,
            "the oracle states the same rule")
        self.assertEqual(model.lifecycle_invariants(
            state, {"kind": "status"}, observed), [])

    def test_the_divergence_invariant_fires_without_the_differential(self):
        # With both executors reverted to the pre-fix shape the differential is blind
        # again (mismatches=0), and only the invariant can catch it -- which is the
        # same lesson §3.2 established for `config_gate`: the invariant is the line
        # that survives a shared-primitive defect.
        half = next(item for item in model.HALVES if item.name == "lifecycle")
        honest_oracle, honest_step = half.oracle, half.step
        honest_invariants = half.check

        def reverted_step(state, item, mutants=()):
            if item["kind"] == "status" and state.phase == "running" \
                    and state.owned and state.forwarding == "0":
                return model._evolve(
                    state, reads=state.reads + 1, nat="owned", state_word="运行中",
                    reason="lan_running",
                    forwarding_claim=model._claim(state.forwarding))
            return honest_step(state, item, mutants=mutants)

        before = run_lifecycle([
            {"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
             "cleanup": "ok"},
            {"kind": "external_forwarding", "value": "0"},
        ])
        item = {"kind": "status"}
        reverted = reverted_step(before, item)
        self.assertEqual(reverted.state_word, "运行中", "the pre-fix answer")
        self.assertIn("running_without_enabled_forwarding_is_recovery",
                      honest_invariants(before, item, reverted),
                      "the invariant is what sees a defect shared by both executors")
        self.assertEqual(honest_invariants(before, item, honest_step(before, item)), [])
        self.assertTrue(honest_oracle(before, item) != reverted)
        self.assertIs(half.oracle, honest_oracle)


class DifferentialTests(unittest.TestCase):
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
        self.assertEqual(half.step(state, witness["event"]), expected)
        actual = half.step(state, witness["event"], mutants=(mutant,))
        self.assertNotEqual(actual, expected,
                            f"{mutant} does not replay at its reported counterexample")
        self.assertEqual(dict(expected.__dict__), witness["expected"],
                         "the reported expected state is the oracle's")
        self.assertEqual(dict(actual.__dict__), witness["actual"],
                         "the reported actual state is the mutant's")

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
                         {"owned", "absent", "unreadable", "foreign", "pending"},
                         "every observation word is reachable")
        self.assertEqual({state.record_owner for state in lifecycle_states},
                         set(model.RECORD_OWNERS),
                         "every record form is reachable")
        self.assertEqual({state.forwarding for state in lifecycle_states}, {"0", "1"})
        self.assertEqual({state.sysctl_ok for state in lifecycle_states}, {True, False},
                         "both a readable and an unreadable sysctl are reachable")

    def test_registry(self):
        self.assertEqual(len(model.MUTANTS), 90)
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
        # 78,419,642 mutant/pair evaluations are declared before the early stop
        # exists; the number is the registry's, not the implementation's, so it
        # must not move. The six halves declare, in `HALVES` order:
        #   lease_book   4,611,266   (the P0-5 lease-restore isolation is not yet
        #                            modelled: see README's remaining-outside scope)
        #   lifecycle   69,510,940   (22,642 states x 187 payloads; the P0-4/P0-5
        #                            rebaseline added the DNS failure domain, the
        #                            capability gap, the seven record forms and the
        #                            external record/sysctl seams, and every lifecycle
        #                            seam is `states x seam`, so this dominates)
        #   dhcp_wire       14,801
        #   dhcp_request 4,268,664   (20 seams the Table 4 product multiplies)
        #   config_gate        696   (29 states x 8 accepted-plan events, three times;
        #                            B6 grew it from 52, B7's namespace dimension to 252,
        #                            B8's third declared namespace -- the second
        #                            incarnation of a reused inode -- to 696, because both
        #                            the state set and the accepted-plan seam grew)
        #   forwarding_owner 13,275  (177 states x 33 verb/reopen events, plus the
        #                            new P0-5 seams; the seven observed forms --
        #                            including `foreign_namespace` -- and the unprovable
        #                            records' pending verdicts grew the seam from 7,442)
        # The per-half figures are recomputed from the registry on every run, so a
        # half that grows without this comment following fails the sum below.
        self.assertEqual(sum(measured.values()), 78419642)
        # The comment above is a claim about five numbers; assert it, so the table
        # cannot drift from the registry while the total stays right by coincidence.
        per_half = {}
        for item in reports.values():
            for half in item["models"]:
                per_half[half["model"]] = per_half.get(half["model"], 0) \
                    + half["declared_pairs"]
        self.assertEqual(per_half, {
            "lease_book": 4611266, "lifecycle": 69510940, "dhcp_wire": 14801,
            "dhcp_request": 4268664, "config_gate": 696,
            "forwarding_owner": 13275})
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
