"""Public CLI and contract-model checks for v0.2.0 network operations."""

import json
import subprocess
import sys
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FORMAL = ROOT / "tools" / "network_operation_formal.py"
sys.path.insert(0, str(ROOT / "tools"))
import network_operation_formal as model  # noqa: E402


def event(kind, **fields):
    return {"kind": kind, **fields}


class NetworkOperationModelTests(unittest.TestCase):
    def run_events(self, events):
        state = model.initial_state()
        for item in events:
            state = model.step(state, item)
        return state

    def test_applied_requires_persistence_write_and_readback(self):
        state = self.run_events([
            event("plan"), event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a"),
            event("accept_save", outcome="ok"),
            event("desired_save", outcome="ok"),
            event("begin_apply"),
            event("write", outcome="ok"),
        ])
        self.assertEqual(state.phase, "applying")
        self.assertEqual(state.actual_effect, "not_started")
        state = model.step(state, event("readback", outcome="consistent"))
        self.assertEqual(state.phase, "applied")
        self.assertFalse(state.result_saved)
        state = model.step(state, event("result_save", outcome="ok"))
        self.assertEqual(state.phase, "applied")
        self.assertEqual(state.durable_phase, "applied")
        self.assertEqual(state.actual_effect, "completed")
        self.assertEqual(state.revision, 1)
        self.assertEqual(state.desired_value, "new")

    def accepted(self):
        return self.run_events([
            event("plan"), event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a"),
            event("accept_save", outcome="ok"), event("desired_save", outcome="ok"),
            event("begin_apply"),
        ])

    def test_lost_write_response_is_unknown_and_replay_does_not_write_again(self):
        state = model.step(self.accepted(), event("write", outcome="ack_unknown"))
        self.assertEqual(state.phase, "unknown")
        self.assertEqual(state.actual_effect, "unknown")
        self.assertFalse(state.compensated)
        self.assertEqual(model.step(state, event("replay", same_input=True)), state)
        self.assertEqual(model.step(state, event("replay", same_input=False)).phase, "rejected")
        state = model.step(state, event("observe", outcome="consistent"))
        self.assertEqual(state.phase, "applied")
        self.assertEqual(state.actual_value, "new")
        state = model.step(state, event("result_save", outcome="ok"))
        self.assertEqual(state.durable_phase, "applied")

    def test_failed_desired_persistence_stops_before_any_kernel_effect(self):
        state = self.run_events([
            event("plan"), event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a"),
            event("accept_save", outcome="ok"), event("desired_save", outcome="unknown"),
        ])
        self.assertEqual(state.phase, "unknown")
        self.assertEqual(state.revision, 0)
        self.assertEqual(state.desired_value, "old")
        self.assertEqual(state.actual_value, "old")
        self.assertEqual(state.applied_effect, "not_started")

    def test_failed_result_persistence_can_be_retried_as_ledger_save_only(self):
        state = self.run_events([
            event("plan"), event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a"),
            event("accept_save", outcome="ok"), event("desired_save", outcome="ok"),
            event("begin_apply"), event("write", outcome="ok"),
            event("readback", outcome="consistent"), event("result_save", outcome="fail"),
        ])
        self.assertEqual(state.phase, "unknown")
        self.assertEqual(state.resume_phase, "applied")
        state = model.step(state, event("result_save", outcome="ok"))
        self.assertEqual(state.phase, "applied")
        self.assertTrue(state.result_saved)
        self.assertEqual(state.durable_phase, "applied")

    def test_compensation_failure_requires_new_rollback_operation_and_reconcile(self):
        state = model.step(self.accepted(), event("write", outcome="partial"))
        state = model.step(state, event("compensate", outcome="fail"))
        self.assertEqual(state.phase, "needs_recovery")
        self.assertEqual(state.desired_value, "new")
        self.assertEqual(state.revision, 1)
        conflict = model.step(state, event("rollback", cas_match=False))
        self.assertEqual(conflict.phase, "rejected")
        self.assertEqual(model._business(conflict), model._business(state))
        rollback = model.step(state, event("rollback", cas_match=True))
        self.assertEqual((rollback.phase, rollback.revision, rollback.desired_value),
                         ("applying", 2, "old"))
        self.assertEqual(rollback.actual_value, "partial")
        rollback = model.step(rollback, event("reconcile", key="reconcile-if-eth0-op-2", initial="drift", write="ok", final="consistent", confirm_irreversible=True))
        self.assertEqual((rollback.phase, rollback.actual_value), ("applied", "old"))
        rollback = model.step(rollback, event("result_save", outcome="ok"))
        self.assertEqual(rollback.durable_phase, "applied")

    def test_cas_and_idempotency_conflicts_have_no_business_effects(self):
        planned = model.step(model.initial_state(), event("plan"))
        planned = model.step(planned, event("lock", operator="operator-a"))
        conflict = model.step(planned, event("submit", valid=True, cas_match=False,
                                             operator="operator-a"))
        self.assertEqual(conflict.phase, "rejected")
        self.assertEqual(model._business(conflict), model._business(planned))
        state = self.accepted()
        before = model._business(state)
        self.assertEqual(model.step(state, event("replay", same_input=True)), state)
        self.assertEqual(model._business(model.step(state, event("replay", same_input=False))), before)

    def test_two_operators_on_same_revision_cannot_both_commit(self):
        first = self.run_events([
            event("plan"), event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a"),
            event("accept_save", outcome="ok"), event("desired_save", outcome="ok"),
        ])
        second = model.step(model.initial_state(), event("plan"))
        second = model.step(second, event("lock", operator="operator-b"))
        second = model.step(second, event("submit", valid=True, cas_match=False,
                                          operator="operator-b"))
        self.assertEqual((first.revision, second.revision), (1, 0))
        self.assertEqual(second.phase, "rejected")
        self.assertEqual(second.actual_value, "old")
        self.assertEqual(second.persisted_effect, "not_started")

    def test_lock_window_reads_revision_before_durable_commit_and_excludes_peer(self):
        planned = model.step(model.initial_state(), event("plan", action="admin_up", key="key-1",
                                                          expected_revision=0))
        held = model.step(planned, event("lock", operator="operator-a"))
        accepted = model.step(held, event("submit", valid=True, cas_match=True,
                                          operator="operator-a", action="admin_up"))
        self.assertEqual((accepted.phase, accepted.revision, accepted.actual_value),
                         ("accepted", 0, "old"))
        self.assertEqual(model.step(accepted, event("lock", operator="operator-b")).reason,
                         "lock-busy")
        peer = model.step(held, event("submit", valid=True, cas_match=True,
                                      operator="operator-b", action="admin_up"))
        self.assertEqual((peer.phase, peer.reason), ("rejected", "lock-busy"))
        self.assertEqual(model._business(peer), model._business(held))
        committed = model.step(accepted, event("accept_save", outcome="ok"))
        committed = model.step(committed, event("desired_save", outcome="ok"))
        self.assertEqual((committed.revision, committed.lock_owner), (1, None))
        windows = model.check_lock_interleavings()
        self.assertEqual(windows["max_commits"], 1)
        self.assertEqual(windows["schedules"], 24)
        self.assertEqual(windows["counterexamples"], [])

    def test_self_lock_and_foreign_unlock_are_rejected_without_effects(self):
        held = model.step(model.initial_state(), event("lock", operator="operator-a"))
        before = model._business(held)
        self.assertEqual(model.step(held, event("lock", operator="operator-a")).reason,
                         "self-lock")
        self.assertEqual(model._business(model.step(held, event("lock", operator="operator-a"))), before)
        foreign = model.step(held, event("unlock", operator="operator-b"))
        self.assertEqual((foreign.phase, foreign.reason), ("rejected", "lock-owner-mismatch"))
        self.assertEqual(model._business(foreign), before)

    def test_same_idempotency_key_rejects_a_different_plan(self):
        first = model.step(model.initial_state(), event("plan", action="admin_up", key="key-1",
                                                        expected_revision=0))
        self.assertEqual(model.step(first, event("plan", action="admin_up", key="key-1",
                                                 expected_revision=0)), first)
        conflict = model.step(first, event("plan", action="ipv4_add", key="key-1",
                                           expected_revision=0))
        self.assertEqual((conflict.phase, conflict.reason),
                         ("rejected", "idempotency-plan-conflict"))
        self.assertEqual(model._business(conflict), model._business(first))

    def test_public_action_vocabulary_has_no_set_get_or_delete(self):
        self.assertEqual(model.ACTIONS,
                         ("admin_up", "admin_down", "ipv4_add", "ipv4_replace"))
        unsupported = model.step(model.initial_state(), event("plan", action="delete"))
        self.assertEqual((unsupported.phase, unsupported.reason),
                         ("rejected", "unsupported-action"))
        self.assertNotIn("get", {item.get("action") for item in model.event_space()
                                  if item["kind"] == "plan"})

    def test_irreversible_actions_require_explicit_confirmation(self):
        for action in model.IRREVERSIBLE_ACTIONS:
            with self.subTest(action=action):
                planned = model.step(model.initial_state(),
                                     event("plan", action=action, expected_revision=0))
                planned = model.step(planned, event("lock", operator="operator-a"))
                rejected = model.step(planned, event("submit", valid=True, cas_match=True,
                                                     operator="operator-a", action=action,
                                                     confirm_irreversible=False))
                self.assertEqual((rejected.phase, rejected.reason),
                                 ("rejected", "irreversible-confirmation-required"))
                self.assertEqual(model._business(rejected), model._business(planned))
                accepted = model.step(planned, event("submit", valid=True, cas_match=True,
                                                     operator="operator-a", action=action,
                                                     confirm_irreversible=True))
                self.assertEqual(accepted.phase, "accepted")

    def test_applied_filters_observed_addresses_to_explicit_network_owned_set(self):
        applied = self.run_events([
            event("plan", action="ipv4_add", expected_revision=0),
            event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a",
                  action="ipv4_add"), event("accept_save", outcome="ok"),
            event("desired_save", outcome="ok"), event("begin_apply"),
            event("write", outcome="ok", action="ipv4_add"),
            event("readback", outcome="consistent"),
        ])
        self.assertEqual(applied.applied_addresses, ("new",))
        observed = model.step(applied, event("get_config", outcome="consistent",
                                             addresses=("extra", "new")))
        self.assertTrue(observed.applied_visible)
        self.assertEqual(observed.applied_addresses, ("new",))
        self.assertEqual(observed.observed_addresses, ("extra", "new"))
        unavailable = model.step(observed, event("get_config", outcome="unobservable",
                                                 addresses=("extra", "new")))
        self.assertFalse(unavailable.applied_visible)
        self.assertEqual(unavailable.observed_addresses, ())
        mismatch = model.step(observed, event("get_config", outcome="drift",
                                              addresses=("extra", "existing")))
        self.assertFalse(mismatch.applied_visible)
        self.assertEqual(mismatch.observed_addresses, ("existing", "extra"))
        recovered = model.step(mismatch, event("get_config", outcome="consistent",
                                               addresses=("new", "extra")))
        self.assertTrue(recovered.applied_visible)
        self.assertEqual(recovered.actual_value, "new")

    def test_reconcile_converges_after_lost_response_and_confirmed_readback(self):
        state = model.step(self.accepted(), event("write", outcome="ack_unknown"))
        self.assertEqual(state.phase, "unknown")
        state = model.step(state, event("reconcile", key="reconcile-if-eth0-op-1",
                                        initial="drift", write="ok", final="consistent"))
        self.assertEqual((state.phase, state.actual_value, state.applied_effect,
                          state.actual_effect, state.lock_owner),
                         ("applied", "new", "completed", "completed", None))

    def test_partial_reconcile_returns_operation_and_key_replay_is_stable(self):
        state = self.accepted()
        request = event("reconcile", key="reconcile-if-eth0-op-1", initial="drift",
                        write="partial", final="consistent")
        wrong_key = model.step(state, event("reconcile", key="stale-reconcile-key",
                                            initial="consistent", write="ok",
                                            final="consistent"))
        self.assertEqual((wrong_key.phase, wrong_key.reason),
                         ("rejected", "reconcile-key-mismatch"))
        self.assertEqual(wrong_key.reconcile_operations, state.reconcile_operations)
        partial = model.step(state, request)
        self.assertEqual(partial.phase, "needs_recovery")
        self.assertEqual(partial.reconcile_operations, (("reconcile-if-eth0-op-1", "needs_recovery"),))
        self.assertEqual(model.step(partial, request), partial)
        with_prior = model.replace(state, reconcile_operations=(("reconcile-if-eth0-op-0", "applied"),))
        retained = model.step(with_prior, request)
        self.assertEqual(retained.reconcile_operations,
                         (("reconcile-if-eth0-op-0", "applied"), ("reconcile-if-eth0-op-1", "needs_recovery")))
        # A new desired revision must not reuse the prior reconcile key.
        advanced = model.step(partial, event("rollback", cas_match=True))
        self.assertEqual(model._reconcile_key(advanced), "reconcile-if-eth0-op-2")
        self.assertNotEqual(model._reconcile_key(advanced), "reconcile-if-eth0-op-1")

    def test_ipv4_actions_reject_admin_up_field(self):
        for action in ("ipv4_add", "ipv4_replace"):
            for admin_up in (True, False):
                with self.subTest(action=action, admin_up=admin_up):
                    rejected = model.step(model.initial_state(), event(
                        "plan", action=action, admin_up=admin_up,
                        expected_revision=0,
                    ))
                    self.assertEqual((rejected.phase, rejected.reason),
                                     ("rejected", "invalid-request"))
                    self.assertEqual(model._business(rejected),
                                     model._business(model.initial_state()))

    def test_reconcile_requires_confirmation_for_irreversible_steps(self):
        state = self.run_events([
            event("plan", action="ipv4_replace", expected_revision=0),
            event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a",
                  action="ipv4_replace", confirm_irreversible=True),
            event("accept_save", outcome="ok"),
            event("desired_save", outcome="ok"),
        ])
        before = model._business(state)
        rejected = model.step(state, event(
            "reconcile", key=model._reconcile_key(state), initial="drift",
            write="ok", final="consistent", confirm_irreversible=False,
        ))
        self.assertEqual((rejected.phase, rejected.reason),
                         ("rejected", "irreversible-confirmation-required"))
        self.assertEqual(model._business(rejected), before)
        self.assertEqual(rejected.reconcile_operations, ())

    def test_reconcile_key_uses_interface_and_operation_identity(self):
        state = self.accepted()
        self.assertEqual(model._reconcile_key(state), "reconcile-if-eth0-op-1")
        state = model.step(state, event("write", outcome="partial"))
        state = model.step(state, event("compensate", outcome="fail"))
        advanced = model.step(state, event("rollback", cas_match=True))
        self.assertEqual(model._reconcile_key(advanced), "reconcile-if-eth0-op-2")

    def test_ipv4_add_preserves_existing_addresses_and_rejects_wrong_action(self):
        state = self.run_events([
            event("plan", action="ipv4_add", key="add-1", expected_revision=0),
            event("lock", operator="operator-a"),
            event("submit", valid=True, cas_match=True, operator="operator-a", action="ipv4_add"),
            event("accept_save", outcome="ok"), event("desired_save", outcome="ok"),
            event("begin_apply"),
        ])
        wrong = model.step(state, event("write", outcome="ok", action="admin_up"))
        self.assertEqual((wrong.phase, wrong.reason), ("rejected", "action-conflict"))
        self.assertEqual(model._business(wrong), model._business(state))
        added = model.step(state, event("write", outcome="ok", action="ipv4_add"))
        self.assertEqual((added.actual_value, added.actual_preserved), ("new", True))

    def test_every_contract_mutant_is_detected_with_a_replayable_counterexample(self):
        for mutant in model.MUTANTS:
            with self.subTest(mutant=mutant):
                report = model.check_model(
                    mutants=(mutant,),
                    event_filter=lambda item, mutant=mutant: model.event_exercises_mutant(mutant, item),
                )
                self.assertEqual(report["status"], "failed")
                self.assertGreater(report["coverage"]["differential"]["mismatches"], 0)
                self.assertTrue(report["counterexamples"])
                self.assertTrue(all("trace" in item for item in report["counterexamples"]
                                    if item["invariant"] != "differential_disabled"))

    def test_disabled_differential_fails_closed(self):
        report = model.check_model(differential=False)
        self.assertEqual(report["status"], "failed")
        self.assertIn("differential_disabled", [item["invariant"] for item in report["counterexamples"]])

    def test_make_formal_runs_both_independent_models(self):
        makefile = (ROOT / "mk" / "formal.mk").read_text(encoding="utf-8")
        self.assertIn("tools/formal_check.py", makefile)
        self.assertIn("tools/network_operation_formal.py", makefile)
        self.assertIn("network_operation_formal_check.py", makefile)
        self.assertNotIn("test_*.py", makefile)

    def test_cli_exhausts_state_event_matrix_without_counterexamples(self):
        result = subprocess.run(
            [sys.executable, str(FORMAL)], cwd=ROOT, text=True, capture_output=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["counterexamples"], [])
        self.assertGreaterEqual(report["coverage"]["state_event_pairs"], 1000)
        self.assertEqual(report["coverage"]["differential"]["mismatches"], 0)
        self.assertEqual(report["coverage"]["differential"]["enabled"], True)
        self.assertEqual(report["coverage"]["actions"], list(model.ACTIONS))
        self.assertEqual(report["coverage"]["lock_windows"],
                         {"schedules": 24, "max_accepted_operators": 1})
        for phase in model.PHASES:
            self.assertIn(phase, report["coverage"]["reachable_phases"])


class ApplyTimeConfirmationRaceTests(unittest.TestCase):
    """Apply/reconcile decide from a fresh observation, never from the plan."""

    def planned(self, *, irreversible=False, action="admin_up"):
        state = model.initial_state()
        state = model.step(state, event("plan", action=action, key="key-1",
                                        expected_revision=0))
        state = model.step(state, event("lock", operator="operator-a"))
        return state

    def submit(self, state, *, confirm=False):
        return model.step(state, event("submit", valid=True, cas_match=True,
                                       operator="operator-a",
                                       confirm_irreversible=confirm))

    def test_apply_redecides_irreversibility_from_the_fresh_observation(self):
        # The plan looked reversible; the interface now has a removable address.
        # Confirmation is then required, and the unconfirmed apply is refused
        # with no ledger or business effect.
        planned = self.planned()
        self.assertFalse(planned.irreversible)
        self.assertFalse(planned.executed_irreversible)
        observed = model.step(planned, event("pre_write_observe", outcome="observable",
                                             irreversible=True))
        self.assertTrue(observed.irreversible)
        self.assertTrue(observed.executed_irreversible)
        rejected = self.submit(observed)
        self.assertEqual((rejected.phase, rejected.reason),
                         ("rejected", "irreversible-confirmation-required"))
        self.assertEqual(model._business(rejected), model._business(observed))
        accepted = self.submit(observed, confirm=True)
        self.assertEqual(accepted.phase, "accepted")

    def test_a_kinder_later_read_never_relaxes_the_plan_verdict(self):
        # The plan declared an irreversible step and the fresh read no longer
        # sees it. The plan-time verdict still stands, so an unconfirmed apply
        # stays refused: consent cannot be silently withdrawn by drift.
        planned = self.planned(irreversible=True, action="ipv4_replace")
        self.assertTrue(planned.irreversible)
        observed = model.step(planned, event("pre_write_observe", outcome="observable",
                                             irreversible=False))
        self.assertTrue(observed.irreversible)
        # The executed step list really has no removal, so the recorded points
        # must be empty even though consent was still required.
        self.assertFalse(observed.executed_irreversible)
        rejected = self.submit(observed)
        self.assertEqual((rejected.phase, rejected.reason),
                         ("rejected", "irreversible-confirmation-required"))
        self.assertEqual(self.submit(observed, confirm=True).phase, "accepted")

    def test_unobservable_apply_is_refused_before_any_effect(self):
        planned = self.planned()
        rejected = model.step(planned, event("pre_write_observe", outcome="unobservable"))
        self.assertEqual((rejected.phase, rejected.reason), ("rejected", "observe-unknown"))
        self.assertEqual(model._business(rejected), model._business(planned))
        # A submit after the failed observation cannot pass either.
        after = self.submit(rejected)
        self.assertEqual(after.phase, "rejected")

    def test_unobservable_reconcile_interface_is_a_named_failure(self):
        committed = self.run_to_persisted()
        key = model._reconcile_key(committed)
        report = model.step(committed, event(
            "reconcile", key=key, initial="consistent", write="ok",
            final="consistent", per_interface="unobservable",
            confirm_irreversible=True,
        ))
        self.assertEqual(report.phase, "failed")
        self.assertEqual(report.reconcile_operations,
                         ((key, "failed"),))
        self.assertEqual((report.applied_effect, report.actual_effect),
                         ("not_started", "not_started"))

    def test_per_interface_irreversibility_cannot_lean_on_the_prescan(self):
        # The pre-scan is clear, but this interface's own fresh plan contains an
        # irreversible step; without confirmation it must stop with zero effects.
        committed = self.run_to_persisted()
        key = model._reconcile_key(committed)
        report = model.step(committed, event(
            "reconcile", key=key, initial="drift", write="ok",
            final="consistent", per_interface="irreversible",
            confirm_irreversible=False,
        ))
        self.assertEqual(report.phase, "failed")
        self.assertEqual(report.reason, "reconcile-irreversible-unconfirmed")
        self.assertEqual((report.applied_effect, report.actual_effect),
                         ("not_started", "not_started"))
        confirmed = model.step(committed, event(
            "reconcile", key=key, initial="drift", write="ok",
            final="consistent", per_interface="irreversible",
            confirm_irreversible=True,
        ))
        self.assertEqual(confirmed.reconcile_operations, ((key, "applied"),))

    def run_to_persisted(self):
        state = self.planned()
        state = self.submit(state, confirm=True)
        state = model.step(state, event("accept_save", outcome="ok"))
        state = model.step(state, event("desired_save", outcome="ok"))
        return state

    def test_new_races_have_dedicated_mutants(self):
        for mutant in ("plan-irreversibility-stale", "observe-failure-as-reversible",
                       "reconcile-prescan-vouches-for-peer",
                       "unknown-effect-left-running"):
            with self.subTest(mutant=mutant):
                self.assertIn(mutant, model.MUTANTS)
                report = model.check_model(
                    mutants=(mutant,),
                    event_filter=lambda item, mutant=mutant:
                        model.event_exercises_mutant(mutant, item),
                )
                self.assertEqual(report["status"], "failed")
                self.assertGreater(report["coverage"]["differential"]["mismatches"], 0)


if __name__ == "__main__":
    unittest.main()
