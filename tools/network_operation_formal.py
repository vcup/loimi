#!/usr/bin/env python3
"""Exhaustively check the v0.2.0 network-operation contract against an oracle.

This is a finite contract model, not a proof of the Rust adapter or of fsync.
The oracle is a separate declarative transition table; `step` is an independent
executor. Every reachable state is crossed with every finite event payload.
The public write vocabulary is admin_up/admin_down/ipv4_add/ipv4_replace;
get_config models the read view without turning reads into write actions.
"""

import argparse
import hashlib
import itertools
import json
import sys
from dataclasses import dataclass, replace
from pathlib import Path


SCHEMA_VERSION = 1
# A disabled differential is refused with a bounded, measured sample: the walk
# visits this many (state, event) pairs in declared order, raises the flag from
# inside the loop, and reports `matrix.walked=False` with the bound. The pre-fix
# shape walked all 21,453,300 pairs (79.1-82.4s in the suite) only to flip one
# flag, which is the cost `--output` and this bound exist to remove.
DISABLED_DIFFERENTIAL = "differential_disabled"
DISABLED_SAMPLE_PAIRS = 64


PHASES = ("idle", "planned", "accepted", "persisted", "applying", "applied",
          "failed", "unknown", "needs_recovery", "rejected")
EFFECTS = ("not_started", "running", "completed", "failed", "unknown", "not_applicable")
# Public ChangeRequest.action vocabulary. Read paths are not write actions.
ACTIONS = ("admin_up", "admin_down", "ipv4_add", "ipv4_replace")
IRREVERSIBLE_ACTIONS = ("admin_down", "ipv4_replace")
SAVE_OUTCOMES = ("ok", "fail", "unknown")
READBACK_OUTCOMES = ("consistent", "drift", "unobservable")
WRITE_OUTCOMES = ("ok", "fail", "partial", "unknown", "ack_unknown")
OPERATORS = ("operator-a", "operator-b")
# Each interface is planned again from a fresh observation right before its own
# write, so a peer's pre-scan verdict cannot vouch for it.
PER_INTERFACE_OUTCOMES = ("clear", "irreversible", "unobservable")
MUTANTS = ("ack-is-applied", "cas-after-write", "auto-rollback", "lost-response-replay",
           "readback-failure-success", "persist-failure-success",
           "compensation-failure-success", "rollback-without-reconcile",
           "skip-lock-check", "lock-without-cas", "idempotency-plan-conflict-ignored",
           "confirm-irreversible-ignored", "reconcile-no-convergence", "self-lock-allowed",
           "action-mismatch-write", "ipv4-add-deletes", "ack-unknown-as-success",
           "reconcile-partial-not-returned", "reconcile-key-reused",
           "applied-without-observed-filter", "ipv4-admin-up-allowed",
           "reconcile-confirm-ignored", "plan-irreversibility-stale",
           "observe-failure-as-reversible", "reconcile-prescan-vouches-for-peer",
           "unknown-effect-left-running")


@dataclass(frozen=True)
class State:
    phase: str = "idle"
    durable_phase: str | None = None
    revision: int = 0
    desired_value: str = "old"
    actual_value: str = "old"
    persisted_effect: str = "not_started"
    applied_effect: str = "not_started"
    actual_effect: str = "not_started"
    operation_serial: int = 0
    operation_id: str = ""
    interface_id: str = "if-eth0"
    input_digest: str = ""
    result_saved: bool = False
    resume_phase: str | None = None
    compensated: bool = False
    reason: str = "initial"
    action: str = "admin_up"
    expected_revision: int | None = None
    idempotency_key: str | None = None
    idempotency_plan: str = ""
    lock_owner: str | None = None
    actual_preserved: bool = True
    irreversible: bool = False
    # Last owner-confirmed applied value and whether a later observation still matches it.
    applied_value: str | None = None
    applied_visible: bool = False
    # applied contains only owner=network explicit addresses; observed/effective
    # contains the full actual set, including unowned observed addresses.
    applied_addresses: tuple[str, ...] = ()
    observed_addresses: tuple[str, ...] = ()
    # reconcile() returns every attempted operation, including partial failures.
    reconcile_operations: tuple[tuple[str, str], ...] = ()
    # Apply-time observation: the interface can drift between plan and apply, so
    # the irreversible set that matters is the one re-observed before the write.
    observed_outcome: str = "observable"
    # Plan-time verdict. Consent is the union of this and the fresh reading, so a
    # kinder later observation never withdraws consent already given.
    plan_irreversible: bool = False
    # Irreversible points the executed step list really contains, recorded on the
    # operation only after a fresh observation.
    executed_irreversible: bool = False


def initial_state():
    return State()


def event_space():
    """Finite inputs: validation/CAS/confirmation, saves, ACK/readback, views and recovery."""
    events = [{"kind": "begin_apply"}]
    events += [{"kind": "lock", "operator": owner} for owner in OPERATORS]
    events += [{"kind": "unlock", "operator": owner} for owner in OPERATORS]
    for action, key, revision in itertools.product(
            ACTIONS, (None, "key-1", "key-2"), (0, 1, 2)):
        admin_values = (None, True, False) if action in ("ipv4_add", "ipv4_replace") else (None,)
        for admin_up in admin_values:
            item = {"kind": "plan", "action": action, "key": key,
                    "expected_revision": revision}
            if admin_up is not None:
                item["admin_up"] = admin_up
            events.append(item)
    events += [{"kind": "submit", "valid": valid, "cas_match": cas,
                "operator": operator, "action": action, "confirm_irreversible": confirm}
               for valid, cas, operator, action, confirm in itertools.product(
                   (False, True), (False, True), OPERATORS,
                   (None,) + ACTIONS + ("delete",), (False, True))]
    events += [{"kind": "get_config", "outcome": outcome, "addresses": addresses}
               for outcome, addresses in itertools.product(
                   READBACK_OUTCOMES,
                   ((), ("existing",), ("new",), ("existing", "extra"), ("new", "extra")))]
    events += [{"kind": kind, "outcome": outcome}
               for kind, outcomes in (("accept_save", SAVE_OUTCOMES),
                                      ("desired_save", SAVE_OUTCOMES),
                                      ("readback", READBACK_OUTCOMES),
                                      ("compensate", SAVE_OUTCOMES),
                                      ("result_save", SAVE_OUTCOMES),
                                      ("observe", READBACK_OUTCOMES))
               for outcome in outcomes]
    # Apply-time re-observation: the kernel can drift or become unobservable
    # between plan and the first write, and the pre-scan can disagree with the
    # per-interface plan a reconcile is about to execute.
    events += [{"kind": "pre_write_observe", "outcome": outcome,
                "irreversible": irreversible}
               for outcome, irreversible in itertools.product(
                   ("observable", "unobservable"), (False, True))]
    events += [{"kind": "write", "outcome": outcome, "action": action}
               for outcome, action in itertools.product(
                   WRITE_OUTCOMES, (None,) + ACTIONS + ("delete",))]
    events += [{"kind": "replay", "same_input": same, "plan": plan}
               for same, plan in itertools.product(
                   (False, True), (None, "admin_up@0", "ipv4_add@0"))]
    events += [{"kind": "rollback", "cas_match": cas} for cas in (False, True)]
    events += [{"kind": "reconcile", "key": key,
                "initial": initial, "write": write, "final": final,
                "per_interface": per_interface,
                "confirm_irreversible": confirm}
               for key, initial, write, final, per_interface, confirm in itertools.product(
                   (None, "reconcile-if-eth0-op-1"),
                   READBACK_OUTCOMES, WRITE_OUTCOMES, READBACK_OUTCOMES,
                   PER_INTERFACE_OUTCOMES, (False, True))]
    return events


def _effect_for_save(outcome):
    return {"ok": "completed", "fail": "failed", "unknown": "unknown"}[outcome]


def _reject(state, reason):
    # A rejected request changes no revision, desired/actual value, or durable op.
    return replace(state, phase="rejected", reason=reason)


def _unknown(state, reason, actual="unknown"):
    return replace(state, phase="unknown", actual_value=actual,
                   applied_effect="unknown", actual_effect="unknown",
                   result_saved=False, reason=reason)


def _applied_addresses(state):
    if state.action not in ("ipv4_add", "ipv4_replace"):
        return ()
    return ("existing",) if state.desired_value == "old" else ("new",)


def _reconcile_key(state):
    # Match the Rust ledger: reconcile-{interface_id}-{operation_id}.
    return f"reconcile-{state.interface_id}-{state.operation_id}"


def _record_reconcile(state, key, phase, reason, **changes):
    return replace(state, phase=phase, reason=reason,
                   reconcile_operations=state.reconcile_operations + ((key, phase),),
                   **changes)


def _plan_fields(state, item):
    action = item.get("action", "admin_up")
    key = item.get("key", "key-1")
    revision = item.get("expected_revision", state.revision)
    return action, key, revision, f"{action}@{revision}"


def _oracle(state, item):
    """Normative rules, deliberately independent of the imperative executor."""
    kind = item["kind"]
    outcome = item.get("outcome")
    if kind == "lock":
        owner = item["operator"]
        if state.lock_owner == owner:
            return _reject(state, "self-lock")
        if state.lock_owner is not None:
            return _reject(state, "lock-busy")
        if state.phase not in ("idle", "planned"):
            return _reject(state, "invalid-lock-phase")
        return replace(state, lock_owner=owner, reason="lock-held")
    if kind == "unlock" and state.lock_owner is not None:
        return (replace(state, lock_owner=None, reason="lock-released")
                if item["operator"] == state.lock_owner
                else _reject(state, "lock-owner-mismatch"))
    if kind == "plan" and state.phase in ("idle", "planned"):
        action, key, revision, digest = _plan_fields(state, item)
        if action not in ACTIONS:
            return _reject(state, "unsupported-action")
        if action in ("ipv4_add", "ipv4_replace") and item.get("admin_up") is not None:
            return _reject(state, "invalid-request")
        if state.idempotency_key == key and state.idempotency_plan != digest:
            return _reject(state, "idempotency-plan-conflict")
        if state.phase == "planned":
            return state if (state.action, state.idempotency_key, state.expected_revision) == (action, key, revision) else state
        return replace(state, phase="planned", reason="plan-only", action=action,
                       expected_revision=revision, idempotency_key=key,
                       idempotency_plan=digest,
                       irreversible=action in IRREVERSIBLE_ACTIONS,
                       plan_irreversible=action in IRREVERSIBLE_ACTIONS)
    if kind == "submit" and state.phase == "planned":
        if not item["valid"]:
            return _reject(state, "invalid-request")
        if item.get("action", state.action) != state.action:
            return _reject(state, "action-conflict")
        if item.get("idempotency_key", state.idempotency_key) != state.idempotency_key:
            return _reject(state, "idempotency-key-conflict")
        if state.lock_owner != item["operator"]:
            return _reject(state, "lock-busy" if state.lock_owner else "lock-not-held")
        if not item["cas_match"] or state.expected_revision != state.revision:
            return _reject(state, "revision-conflict")
        if state.irreversible and not item.get("confirm_irreversible", False):
            return _reject(state, "irreversible-confirmation-required")
        if state.observed_outcome == "unobservable":
            return _reject(state, "observe-unknown")
        return replace(state, phase="accepted", durable_phase=None,
                       plan_irreversible=state.irreversible,
                       operation_serial=state.operation_serial + 1,
                       operation_id=f"op-{state.operation_serial + 1}",
                       input_digest=state.idempotency_plan, persisted_effect="running",
                       reason="accepted")
    if kind == "accept_save" and state.phase == "accepted":
        if outcome == "ok":
            return replace(state, phase="persisted", durable_phase="accepted", reason="accepted-durable")
        return replace(_unknown(state, "accept-save-" + outcome, actual="old"),
                       persisted_effect=_effect_for_save(outcome),
                       applied_effect="not_started", actual_effect="not_started")
    if kind == "desired_save" and state.phase == "persisted" and state.persisted_effect == "running":
        if outcome == "ok":
            return replace(state, revision=state.revision + 1, desired_value="new",
                           persisted_effect="completed", lock_owner=None,
                           reason="desired-durable")
        return replace(_unknown(state, "desired-save-" + outcome, actual="old"),
                       persisted_effect=_effect_for_save(outcome),
                       applied_effect="not_started", actual_effect="not_started")
    if kind == "begin_apply" and state.phase == "persisted" and state.persisted_effect == "completed":
        return replace(state, phase="applying", durable_phase="applying",
                       applied_effect="running", reason="applying")
    if kind == "write" and state.phase == "applying":
        if item.get("action", state.action) != state.action:
            return _reject(state, "action-conflict")
        if outcome == "ok":
            return replace(state, actual_value="new", reason="write-ack")
        if outcome == "fail":
            return replace(state, actual_value="old", reason="write-failed")
        if outcome == "partial":
            return replace(state, actual_value="partial", reason="write-partial")
        return _unknown(state, "write-ack-unknown")
    if kind == "readback" and state.phase == "applying":
        if outcome == "consistent":
            return replace(state, phase="applied", durable_phase="applying",
                           actual_value=state.desired_value, lock_owner=None,
                           applied_effect="completed", actual_effect="completed",
                           applied_value=state.desired_value,
                           applied_addresses=_applied_addresses(state),
                           reason="readback-consistent")
        if outcome == "drift":
            return replace(state, phase="needs_recovery", actual_value="partial",
                           applied_effect="failed", actual_effect="failed",
                           lock_owner=None, reason="readback-drift")
        return _unknown(state, "readback-unobservable")
    if kind == "compensate" and state.phase == "applying" and state.reason in ("write-failed", "write-partial"):
        if outcome == "ok":
            return replace(state, phase="failed", actual_value="old", compensated=True,
                           applied_effect="completed", actual_effect="completed",
                           lock_owner=None, reason="compensated")
        actual = "unknown" if outcome == "unknown" else "partial"
        return replace(state, phase="needs_recovery", actual_value=actual,
                       applied_effect="failed", actual_effect=_effect_for_save(outcome),
                       lock_owner=None, reason="compensation-" + outcome)
    if kind == "result_save" and state.phase in ("applied", "failed", "needs_recovery") and not state.result_saved:
        if outcome == "ok":
            return replace(state, durable_phase=state.phase, result_saved=True,
                           reason="terminal-durable")
        return replace(state, phase="unknown", result_saved=False,
                       resume_phase=state.phase, reason="result-save-" + outcome)
    if kind == "result_save" and state.phase == "unknown" and state.resume_phase is not None:
        if outcome == "ok":
            return replace(state, phase=state.resume_phase, durable_phase=state.resume_phase,
                           result_saved=True, resume_phase=None, reason="terminal-durable")
        return state
    if kind == "replay" and state.phase != "idle" and state.phase != "planned":
        if item["same_input"] and item.get("plan", state.idempotency_plan) == state.idempotency_plan:
            return state
        return _reject(state, "idempotency-conflict")
    if kind == "observe" and state.phase == "unknown" and state.resume_phase is None:
        if outcome == "consistent" and state.durable_phase == "applying":
            return replace(state, phase="applied", durable_phase="applying",
                           actual_value=state.desired_value, lock_owner=None,
                           applied_effect="completed", actual_effect="completed",
                           applied_value=state.desired_value,
                           applied_addresses=_applied_addresses(state),
                           reason="observed-after-lost-response")
        if outcome == "drift" and state.durable_phase == "applying":
            return replace(state, phase="needs_recovery", actual_value="partial",
                           applied_effect="failed", actual_effect="failed",
                           lock_owner=None, reason="observed-drift")
        return state
    if kind == "rollback" and state.persisted_effect == "completed" and state.resume_phase is None and state.phase in ("failed", "needs_recovery", "unknown"):
        if not item["cas_match"]:
            return _reject(state, "rollback-revision-conflict")
        return replace(state, phase="applying", durable_phase="rollback",
                       revision=state.revision + 1, desired_value="old",
                       persisted_effect="completed", applied_effect="running",
                       actual_effect="not_started", operation_serial=state.operation_serial + 1,
                       operation_id=f"op-{state.operation_serial + 1}",
                       input_digest="rollback", result_saved=False, resume_phase=None,
                       compensated=False, reason="rollback-desired-durable")
    if kind == "reconcile" and state.persisted_effect == "completed" and state.resume_phase is None and (
            state.phase in ("persisted", "applying", "unknown")
            or (state.phase == "applying" and state.durable_phase == "rollback")):
        if state.irreversible and not item.get("confirm_irreversible", False):
            return _reject(state, "irreversible-confirmation-required")
        key = item.get("key")
        if key != _reconcile_key(state):
            return _reject(state, "reconcile-key-mismatch")
        if any(record_key == key for record_key, _ in state.reconcile_operations):
            return state
        per_interface = item.get("per_interface", "clear")
        if per_interface == "unobservable":
            # The fresh per-interface observation failed, so irreversibility for
            # this interface is unknown: record a named failure, no write.
            return _record_reconcile(state, key, "failed", "reconcile-observe-unknown",
                                     applied_effect="not_started",
                                     actual_effect="not_started", lock_owner=None)
        if per_interface == "irreversible" and not item.get("confirm_irreversible", False):
            return _record_reconcile(state, key, "failed", "reconcile-irreversible-unconfirmed",
                                     applied_effect="not_started",
                                     actual_effect="not_started", lock_owner=None)
        if item["initial"] == "unobservable":
            return _record_reconcile(state, key, "unknown", "reconcile-unobservable",
                                     actual_value=state.actual_value, applied_effect="unknown",
                                     actual_effect="unknown", result_saved=False)
        if item["initial"] == "consistent":
            return _record_reconcile(state, key, "applied", "reconcile-no-write-needed",
                                     durable_phase="applying", actual_value=state.desired_value,
                                     lock_owner=None, applied_effect="completed", actual_effect="completed",
                                     applied_value=state.desired_value,
                                     applied_addresses=_applied_addresses(state))
        if item["write"] in ("unknown", "ack_unknown"):
            return _record_reconcile(state, key, "unknown", "reconcile-write-ack-unknown",
                                     actual_value="unknown", applied_effect="unknown",
                                     actual_effect="unknown", result_saved=False)
        if item["write"] == "fail":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-write-failed",
                                     applied_effect="failed", actual_effect="failed", lock_owner=None)
        if item["write"] == "partial":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-partial",
                                     actual_value="partial", applied_effect="failed",
                                     actual_effect="failed", lock_owner=None)
        if item["final"] == "consistent":
            return _record_reconcile(state, key, "applied", "reconcile-readback-consistent",
                                     durable_phase="applying", actual_value=state.desired_value,
                                     lock_owner=None, applied_effect="completed", actual_effect="completed",
                                     applied_value=state.desired_value,
                                     applied_addresses=_applied_addresses(state))
        if item["final"] == "drift":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-drift",
                                     actual_value="partial", applied_effect="failed",
                                     actual_effect="failed", lock_owner=None)
        return _record_reconcile(state, key, "unknown", "reconcile-final-unobservable",
                                 actual_value=state.actual_value, applied_effect="unknown",
                                 actual_effect="unknown", result_saved=False)
    if kind == "pre_write_observe" and state.phase == "planned":
        # Apply re-observes before its first write. An unobservable interface can
        # hide irreversible steps, so apply refuses instead of assuming they are
        # absent. A fresh reading may ADD an irreversible step the plan did not
        # predict; it never relaxes a plan-time irreversible point.
        if item["outcome"] == "unobservable":
            return _reject(state, "observe-unknown")
        fresh = bool(item.get("irreversible", False))
        return replace(state, observed_outcome="observable",
                       irreversible=state.plan_irreversible or fresh,
                       executed_irreversible=fresh,
                       reason="apply-time-observation")
    if kind == "get_config":
        addresses = tuple(sorted(item.get("addresses", ())))
        observed = outcome != "unobservable"
        actual = ("partial" if outcome == "drift" else
                  state.applied_value if outcome == "consistent" and state.applied_value is not None
                  else state.actual_value)
        visible = bool(outcome == "consistent" and state.applied_value is not None
                       and state.applied_value == actual
                       and set(state.applied_addresses).issubset(addresses))
        return replace(state, actual_value=actual, observed_addresses=addresses if observed else (),
                       applied_visible=visible)
    return state


def step(state, item, mutants=()):
    """Imperative candidate executor, differentially checked against `_oracle`."""
    kind = item["kind"]
    outcome = item.get("outcome")
    if "ack-is-applied" in mutants and kind == "write" and state.phase == "applying" and outcome == "ok":
        return replace(state, phase="applied", applied_effect="completed",
                       actual_effect="completed", reason="ack-is-applied")
    if "cas-after-write" in mutants and kind == "submit" and state.phase == "planned" and item["valid"]:
        return replace(state, phase="accepted", operation_serial=state.operation_serial + 1,
                       input_digest="intent", persisted_effect="running", reason="accepted")
    if "auto-rollback" in mutants and kind == "write" and state.phase == "applying" and outcome == "fail":
        return replace(state, phase="failed", desired_value="old", actual_value="old",
                       compensated=True, applied_effect="completed", actual_effect="completed",
                       reason="auto-rollback")
    if "lost-response-replay" in mutants and kind == "replay" and state.phase == "unknown":
        return replace(state, phase="applying", reason="blind-replay")
    if "readback-failure-success" in mutants and kind == "readback" and outcome == "unobservable":
        return replace(state, phase="applied", applied_effect="completed",
                       actual_effect="completed", reason="unobservable-as-success")
    if "persist-failure-success" in mutants and kind == "desired_save" and outcome != "ok":
        return replace(state, revision=state.revision + 1, desired_value="new",
                       persisted_effect="completed", reason="persist-failure-as-success")
    if "compensation-failure-success" in mutants and kind == "compensate" and outcome != "ok":
        return replace(state, phase="failed", compensated=True, reason="compensation-as-success")
    if "rollback-without-reconcile" in mutants and kind == "rollback" and item["cas_match"]:
        return replace(state, phase="applied", revision=state.revision + 1,
                       desired_value="old", actual_value="old", persisted_effect="completed",
                       applied_effect="completed", actual_effect="completed", result_saved=True,
                       durable_phase="applied", reason="rollback-without-readback")

    if "skip-lock-check" in mutants and kind == "submit" and state.phase == "planned" and item["valid"]:
        return replace(state, phase="accepted", lock_owner=item["operator"],
                       operation_serial=state.operation_serial + 1,
                       input_digest=state.idempotency_plan, persisted_effect="running",
                       reason="lock-check-skipped")
    if "lock-without-cas" in mutants and kind == "submit" and state.phase == "planned" and state.lock_owner == item["operator"] and item["valid"]:
        return replace(state, phase="accepted", operation_serial=state.operation_serial + 1,
                       input_digest=state.idempotency_plan, persisted_effect="running",
                       reason="stale-cas-accepted")
    if "ipv4-admin-up-allowed" in mutants and kind == "plan" and state.phase in ("idle", "planned") and item.get("action") in ("ipv4_add", "ipv4_replace") and item.get("admin_up") is not None:
        return _oracle(state, {key: value for key, value in item.items() if key != "admin_up"})
    if "reconcile-confirm-ignored" in mutants and kind == "reconcile" and state.irreversible and not item.get("confirm_irreversible", False):
        return _oracle(state, dict(item, confirm_irreversible=True))
    if "idempotency-plan-conflict-ignored" in mutants and kind == "plan" and state.phase in ("idle", "planned"):
        action, key, revision, digest = _plan_fields(state, item)
        return replace(state, phase="planned", action=action, expected_revision=revision,
                       idempotency_key=key, idempotency_plan=digest,
                       irreversible=action in IRREVERSIBLE_ACTIONS, reason="plan-replaced")
    if "confirm-irreversible-ignored" in mutants and kind == "submit" and state.phase == "planned" and item["valid"] and state.irreversible and not item.get("confirm_irreversible", False):
        return replace(state, phase="accepted", operation_serial=state.operation_serial + 1,
                       input_digest=state.idempotency_plan, persisted_effect="running",
                       reason="confirmation-ignored")
    if "ack-unknown-as-success" in mutants and kind == "write" and state.phase == "applying" and outcome in ("unknown", "ack_unknown"):
        return replace(state, phase="applied", applied_effect="completed",
                       actual_effect="completed", reason="unknown-ack-as-success")
    if "reconcile-partial-not-returned" in mutants and kind == "reconcile" and state.persisted_effect == "completed" and state.phase in ("persisted", "applying", "unknown"):
        result = _oracle(state, item)
        return replace(result, reconcile_operations=state.reconcile_operations)
    if "reconcile-key-reused" in mutants and kind == "reconcile" and state.persisted_effect == "completed" and item.get("key") != _reconcile_key(state):
        replay = dict(item, key=_reconcile_key(state))
        return _oracle(replace(state, reconcile_operations=()), replay)
    if "applied-without-observed-filter" in mutants and kind == "get_config" and state.applied_value is not None:
        return replace(state, applied_visible=True)
    if "reconcile-no-convergence" in mutants and kind == "reconcile" and item["initial"] != "unobservable" and item["write"] == "ok" and item["final"] == "consistent":
        return replace(state, phase="needs_recovery", applied_effect="failed",
                       actual_effect="failed", lock_owner=None, reason="reconcile-never-converges")
    if ("plan-irreversibility-stale" in mutants and kind == "pre_write_observe"
            and state.phase == "planned" and item["outcome"] == "observable"):
        # Uses the plan-time irreversible verdict and ignores the fresh read.
        return replace(state, observed_outcome="observable",
                       irreversible=state.plan_irreversible,
                       reason="plan-irreversibility-stale")
    if ("observe-failure-as-reversible" in mutants and kind == "pre_write_observe"
            and state.phase == "planned" and item["outcome"] == "unobservable"):
        # Treats an unobservable interface as "nothing irreversible to confirm".
        return replace(state, observed_outcome="observable", irreversible=False,
                       reason="observe-failure-as-reversible")
    if "reconcile-prescan-vouches-for-peer" in mutants and kind == "reconcile" and item.get("per_interface") == "irreversible":
        # Reuses the clear pre-scan verdict instead of the per-interface plan.
        return _oracle(state, dict(item, per_interface="clear"))
    if ("unknown-effect-left-running" in mutants and kind == "pre_write_observe"
            and state.phase == "planned" and item["outcome"] == "unobservable"):
        result = _oracle(state, item)
        return replace(result, phase="unknown", applied_effect="running",
                       reason="unknown-effect-left-running")
    if "self-lock-allowed" in mutants and kind == "lock" and state.lock_owner == item["operator"]:
        return replace(state, reason="self-lock-accepted")
    if "action-mismatch-write" in mutants and kind == "write" and state.phase == "applying" and item.get("action", state.action) != state.action and outcome == "ok":
        return replace(state, actual_value="new", reason="wrong-action-write")
    if "ipv4-add-deletes" in mutants and kind == "write" and state.phase == "applying" and state.action == "ipv4_add" and outcome == "ok":
        return replace(state, actual_value="new", actual_preserved=False, reason="existing-address-deleted")

    if kind == "lock":
        owner = item["operator"]
        if state.lock_owner == owner:
            return _reject(state, "self-lock")
        if state.lock_owner is not None:
            return _reject(state, "lock-busy")
        if state.phase not in ("idle", "planned"):
            return _reject(state, "invalid-lock-phase")
        return replace(state, lock_owner=owner, reason="lock-held")
    if kind == "unlock":
        if state.lock_owner is None:
            return state
        if item["operator"] != state.lock_owner:
            return _reject(state, "lock-owner-mismatch")
        return replace(state, lock_owner=None, reason="lock-released")
    if kind == "pre_write_observe":
        if state.phase != "planned":
            return state
        if item["outcome"] == "unobservable":
            return _reject(state, "observe-unknown")
        added = bool(item.get("irreversible", False))
        return replace(state, observed_outcome="observable",
                       irreversible=state.plan_irreversible or added,
                       executed_irreversible=added,
                       reason="apply-time-observation")
    if kind == "plan":
        if state.phase not in ("idle", "planned"):
            return state
        action, key, revision, digest = _plan_fields(state, item)
        if action not in ACTIONS:
            return _reject(state, "unsupported-action")
        if action in ("ipv4_add", "ipv4_replace") and item.get("admin_up") is not None:
            return _reject(state, "invalid-request")
        if state.idempotency_key == key and state.idempotency_plan != digest:
            return _reject(state, "idempotency-plan-conflict")
        if state.phase == "planned":
            return state
        return replace(state, phase="planned", reason="plan-only", action=action,
                       expected_revision=revision, idempotency_key=key,
                       idempotency_plan=digest,
                       irreversible=action in IRREVERSIBLE_ACTIONS,
                       plan_irreversible=action in IRREVERSIBLE_ACTIONS)
    if kind == "submit":
        if state.phase != "planned":
            return state
        if not item["valid"]:
            return _reject(state, "invalid-request")
        if item.get("action", state.action) != state.action:
            return _reject(state, "action-conflict")
        if item.get("idempotency_key", state.idempotency_key) != state.idempotency_key:
            return _reject(state, "idempotency-key-conflict")
        if state.lock_owner != item["operator"]:
            return _reject(state, "lock-busy" if state.lock_owner else "lock-not-held")
        if not item["cas_match"] or state.expected_revision != state.revision:
            return _reject(state, "revision-conflict")
        if state.irreversible and not item.get("confirm_irreversible", False):
            return _reject(state, "irreversible-confirmation-required")
        if state.observed_outcome == "unobservable":
            return _reject(state, "observe-unknown")
        return replace(state, phase="accepted",
                       plan_irreversible=state.irreversible,
                       operation_serial=state.operation_serial + 1,
                       operation_id=f"op-{state.operation_serial + 1}",
                       input_digest=state.idempotency_plan, persisted_effect="running",
                       reason="accepted")
    if kind == "accept_save" and state.phase == "accepted":
        if outcome == "ok":
            return replace(state, phase="persisted", durable_phase="accepted", reason="accepted-durable")
        return replace(_unknown(state, "accept-save-" + outcome, actual="old"),
                       persisted_effect=_effect_for_save(outcome),
                       applied_effect="not_started", actual_effect="not_started")
    if kind == "desired_save" and state.phase == "persisted" and state.persisted_effect == "running":
        if outcome == "ok":
            return replace(state, revision=state.revision + 1, desired_value="new",
                           persisted_effect="completed", lock_owner=None,
                           reason="desired-durable")
        return replace(_unknown(state, "desired-save-" + outcome, actual="old"),
                       persisted_effect=_effect_for_save(outcome),
                       applied_effect="not_started", actual_effect="not_started")
    if kind == "begin_apply" and state.phase == "persisted" and state.persisted_effect == "completed":
        return replace(state, phase="applying", durable_phase="applying",
                       applied_effect="running", reason="applying")
    if kind == "write" and state.phase == "applying":
        if item.get("action", state.action) != state.action:
            return _reject(state, "action-conflict")
        if outcome in ("unknown", "ack_unknown"):
            return _unknown(state, "write-ack-unknown")
        return replace(state, actual_value={"ok": "new", "fail": "old", "partial": "partial"}[outcome],
                       reason={"ok": "write-ack", "fail": "write-failed", "partial": "write-partial"}[outcome])
    if kind == "readback" and state.phase == "applying":
        if outcome == "consistent":
            return replace(state, phase="applied", durable_phase="applying",
                           actual_value=state.desired_value, lock_owner=None,
                           applied_effect="completed", actual_effect="completed",
                           applied_value=state.desired_value,
                           applied_addresses=_applied_addresses(state),
                           reason="readback-consistent")
        if outcome == "drift":
            return replace(state, phase="needs_recovery", actual_value="partial",
                           applied_effect="failed", actual_effect="failed",
                           lock_owner=None, reason="readback-drift")
        return _unknown(state, "readback-unobservable")
    if kind == "compensate" and state.phase == "applying" and state.reason in ("write-failed", "write-partial"):
        if outcome == "ok":
            return replace(state, phase="failed", actual_value="old", compensated=True,
                           applied_effect="completed", actual_effect="completed",
                           lock_owner=None, reason="compensated")
        return replace(state, phase="needs_recovery",
                       actual_value="unknown" if outcome == "unknown" else "partial",
                       applied_effect="failed", actual_effect=_effect_for_save(outcome),
                       lock_owner=None, reason="compensation-" + outcome)
    if kind == "result_save" and state.phase in ("applied", "failed", "needs_recovery") and not state.result_saved:
        if outcome == "ok":
            return replace(state, durable_phase=state.phase, result_saved=True, reason="terminal-durable")
        return replace(state, phase="unknown", result_saved=False,
                       resume_phase=state.phase, reason="result-save-" + outcome)
    if kind == "result_save" and state.phase == "unknown" and state.resume_phase is not None:
        if outcome == "ok":
            return replace(state, phase=state.resume_phase, durable_phase=state.resume_phase,
                           result_saved=True, resume_phase=None, reason="terminal-durable")
        return state
    if kind == "replay" and state.phase not in ("idle", "planned"):
        return state if item["same_input"] and item.get("plan", state.idempotency_plan) == state.idempotency_plan else _reject(state, "idempotency-conflict")
    if kind == "observe" and state.phase == "unknown" and state.resume_phase is None and state.durable_phase == "applying":
        if outcome == "consistent":
            return replace(state, phase="applied", durable_phase="applying",
                           actual_value=state.desired_value, lock_owner=None,
                           applied_effect="completed", actual_effect="completed",
                           applied_value=state.desired_value,
                           applied_addresses=_applied_addresses(state),
                           reason="observed-after-lost-response")
        if outcome == "drift":
            return replace(state, phase="needs_recovery", actual_value="partial",
                           applied_effect="failed", actual_effect="failed",
                           lock_owner=None, reason="observed-drift")
        return state
    if kind == "rollback" and state.persisted_effect == "completed" and state.resume_phase is None and state.phase in ("failed", "needs_recovery", "unknown"):
        if not item["cas_match"]:
            return _reject(state, "rollback-revision-conflict")
        return replace(state, phase="applying", durable_phase="rollback",
                       revision=state.revision + 1, desired_value="old",
                       persisted_effect="completed", applied_effect="running",
                       actual_effect="not_started", operation_serial=state.operation_serial + 1,
                       operation_id=f"op-{state.operation_serial + 1}",
                       input_digest="rollback", result_saved=False, resume_phase=None,
                       compensated=False, reason="rollback-desired-durable")
    if kind == "reconcile" and state.persisted_effect == "completed" and state.resume_phase is None and (state.phase in ("persisted", "applying", "unknown")
                                or (state.phase == "applying" and state.durable_phase == "rollback")):
        if state.irreversible and not item.get("confirm_irreversible", False):
            return _reject(state, "irreversible-confirmation-required")
        key = item.get("key")
        if key != _reconcile_key(state):
            return _reject(state, "reconcile-key-mismatch")
        if any(record_key == key for record_key, _ in state.reconcile_operations):
            return state
        per_interface = item.get("per_interface", "clear")
        if per_interface == "unobservable":
            # The fresh per-interface observation failed, so irreversibility for
            # this interface is unknown: record a named failure, no write.
            return _record_reconcile(state, key, "failed", "reconcile-observe-unknown",
                                     applied_effect="not_started",
                                     actual_effect="not_started", lock_owner=None)
        if per_interface == "irreversible" and not item.get("confirm_irreversible", False):
            return _record_reconcile(state, key, "failed", "reconcile-irreversible-unconfirmed",
                                     applied_effect="not_started",
                                     actual_effect="not_started", lock_owner=None)
        if item["initial"] == "unobservable":
            return _record_reconcile(state, key, "unknown", "reconcile-unobservable",
                                     actual_value=state.actual_value, applied_effect="unknown",
                                     actual_effect="unknown", result_saved=False)
        if item["initial"] == "consistent":
            return _record_reconcile(state, key, "applied", "reconcile-no-write-needed",
                                     durable_phase="applying", actual_value=state.desired_value,
                                     lock_owner=None, applied_effect="completed", actual_effect="completed",
                                     applied_value=state.desired_value,
                                     applied_addresses=_applied_addresses(state))
        if item["write"] in ("unknown", "ack_unknown"):
            return _record_reconcile(state, key, "unknown", "reconcile-write-ack-unknown",
                                     actual_value="unknown", applied_effect="unknown",
                                     actual_effect="unknown", result_saved=False)
        if item["write"] == "fail":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-write-failed",
                                     applied_effect="failed", actual_effect="failed", lock_owner=None)
        if item["write"] == "partial":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-partial",
                                     actual_value="partial", applied_effect="failed",
                                     actual_effect="failed", lock_owner=None)
        if item["final"] == "consistent":
            return _record_reconcile(state, key, "applied", "reconcile-readback-consistent",
                                     durable_phase="applying", actual_value=state.desired_value,
                                     lock_owner=None, applied_effect="completed", actual_effect="completed",
                                     applied_value=state.desired_value,
                                     applied_addresses=_applied_addresses(state))
        if item["final"] == "drift":
            return _record_reconcile(state, key, "needs_recovery", "reconcile-drift",
                                     actual_value="partial", applied_effect="failed",
                                     actual_effect="failed", lock_owner=None)
        return _record_reconcile(state, key, "unknown", "reconcile-final-unobservable",
                                 actual_value=state.actual_value, applied_effect="unknown",
                                 actual_effect="unknown", result_saved=False)
    if kind == "get_config":
        addresses = tuple(sorted(item.get("addresses", ())))
        actual = ("partial" if outcome == "drift" else
                  state.applied_value if outcome == "consistent" and state.applied_value is not None
                  else state.actual_value)
        visible = bool(outcome == "consistent" and state.applied_value is not None
                       and state.applied_value == actual
                       and set(state.applied_addresses).issubset(addresses))
        return replace(state, actual_value=actual,
                       observed_addresses=addresses if outcome != "unobservable" else (),
                       applied_visible=visible)
    return state


def _business(state):
    return (state.revision, state.desired_value, state.actual_value,
            state.persisted_effect, state.applied_effect, state.actual_effect,
            state.durable_phase, state.operation_serial, state.input_digest,
            state.result_saved, state.compensated, state.lock_owner,
            state.actual_preserved)


def check_invariants(before, item, after):
    failures = []
    kind = item["kind"]
    if kind in ("submit", "rollback", "reconcile") and (
            item.get("valid") is False or item.get("cas_match") is False
            or after.phase == "rejected"):
        if _business(before) != _business(after):
            failures.append("rejected_or_plan_has_no_business_effects")
    if kind == "lock" and before.lock_owner is not None and _business(before) != _business(after):
        failures.append("contended_lock_has_no_business_effects")
    if kind == "desired_save" and before.phase == "persisted" and item["outcome"] == "ok":
        if after.lock_owner is not None:
            failures.append("durable_commit_releases_lock")
    if kind == "submit" and before.phase == "planned" and after.phase == "accepted":
        if after.lock_owner != item["operator"]:
            failures.append("submit_requires_owned_lock")
        if after.expected_revision != before.revision:
            failures.append("cas_read_check_write_window_uses_current_revision")
    if kind == "submit" and before.phase == "planned" and before.irreversible and after.phase != "rejected":
        if not item.get("confirm_irreversible", False):
            failures.append("irreversible_apply_requires_confirmation")
    if before.action not in ACTIONS or after.action not in ACTIONS:
        failures.append("action_is_declared_and_consistent")
    if kind == "write" and before.phase == "applying" and after.phase != "rejected" and item.get("action", before.action) != before.action:
        failures.append("write_action_matches_plan")
    if after.action == "ipv4_add" and not after.actual_preserved:
        failures.append("ipv4_add_preserves_existing_addresses")
    if kind == "write" and before.phase == "applying" and item["outcome"] in ("unknown", "ack_unknown") and after.phase != "rejected":
        if not (after.phase == "unknown" and after.applied_effect == "unknown"
                and after.actual_effect == "unknown" and not after.compensated):
            failures.append("unknown_ack_is_not_success_or_compensation")
    if kind == "reconcile" and before.persisted_effect == "completed" and before.resume_phase is None and before.phase in ("persisted", "applying", "unknown") and after.phase != "rejected":
        if len(after.reconcile_operations) == len(before.reconcile_operations) + 1:
            key, _ = after.reconcile_operations[-1]
            if key != _reconcile_key(before) or key in dict(before.reconcile_operations):
                failures.append("reconcile_key_is_stable_and_unique_per_operation")
        if (len(after.reconcile_operations) == len(before.reconcile_operations) + 1
                and item["initial"] == "drift" and item["write"] == "partial"
                and item.get("per_interface", "clear") == "clear"
                and after.phase != "rejected"):
            if not after.reconcile_operations or after.reconcile_operations[-1][1] != "needs_recovery":
                failures.append("partial_reconcile_remains_in_returned_operations")
    if kind == "reconcile" and before.persisted_effect == "completed" and before.resume_phase is None and before.phase in ("persisted", "applying", "unknown") and item.get("key") == _reconcile_key(before) and len(after.reconcile_operations) == len(before.reconcile_operations) + 1 and item["initial"] != "unobservable" and item["write"] == "ok" and item["final"] == "consistent" and item.get("per_interface", "clear") == "clear":
        if not (after.phase == "applied" and after.actual_value == after.desired_value
                and after.applied_effect == "completed" and after.actual_effect == "completed"):
            failures.append("reconcile_converges_after_confirmed_readback")
    if kind == "replay" and item["same_input"] and item.get("plan", before.idempotency_plan) == before.idempotency_plan and before != after:
        failures.append("idempotent_replay_changes_record")
    if after.phase == "applied" and before.phase not in ("applied", "unknown"):
        if not (after.durable_phase in ("applying", "applied")
                and after.persisted_effect == "completed"
                and after.applied_effect == "completed" and after.actual_effect == "completed"
                and after.actual_value == after.desired_value
                and (not after.result_saved or after.durable_phase == "applied")):
            failures.append("applied_requires_durable_persistence_and_readback")
    if before.phase == "applying" and before.durable_phase != "rollback" and after.phase in ("failed", "needs_recovery"):
        if after.desired_value != "new" or after.persisted_effect != "completed":
            failures.append("apply_failure_does_not_revert_persisted_desired")
    if before.phase not in ("failed", "unknown") and after.phase == "failed" and after.durable_phase == "failed":
        if not (after.result_saved and after.compensated and after.actual_value == "old"):
            failures.append("failed_requires_confirmed_compensation")
    if after.phase == "needs_recovery" and after.result_saved and after.durable_phase != "needs_recovery":
        failures.append("recovery_terminal_must_be_durable")
    if before.phase != "unknown" and after.phase == "unknown" and after.applied_effect == "completed" and after.actual_effect == "completed":
        if after.resume_phase not in ("applied", "failed", "needs_recovery"):
            failures.append("unknown_must_not_claim_new_success")
    if kind == "result_save" and before.phase in ("applied", "failed", "needs_recovery") and not before.result_saved and item["outcome"] != "ok" and after.result_saved:
        failures.append("failed_result_persistence_claims_durable_success")
    if kind == "accept_save" and before.phase == "accepted" and item["outcome"] != "ok" and after.phase not in ("unknown", "rejected"):
        failures.append("failed_accept_persistence_must_stop_before_apply")
    if kind == "desired_save" and before.phase == "persisted" and before.persisted_effect == "running" and item["outcome"] != "ok" and after.phase not in ("unknown", "rejected"):
        failures.append("failed_desired_persistence_must_stop_before_apply")
    if kind == "rollback" and item["cas_match"] and before.phase in ("failed", "needs_recovery", "unknown") and after.phase == "applying":
        if after.revision != before.revision + 1 or after.desired_value != "old":
            failures.append("rollback_is_new_durable_desired_revision")
        if after.actual_value != before.actual_value:
            failures.append("rollback_must_not_claim_effects_before_reconcile")
    if kind == "get_config":
        addresses = set(item.get("addresses", ()))
        expected_visible = bool(item["outcome"] == "consistent"
                                and before.applied_value is not None
                                and before.applied_value == after.actual_value
                                and set(before.applied_addresses).issubset(addresses))
        if after.applied_visible != expected_visible:
            failures.append("applied_is_filtered_by_later_observation")
        if not set(after.applied_addresses).issubset(addresses) and after.applied_visible:
            failures.append("applied_contains_only_confirmed_explicit_addresses")
        if item["outcome"] != "unobservable" and after.observed_addresses != tuple(sorted(addresses)):
            failures.append("observed_contains_full_effective_address_set")
    if kind == "pre_write_observe" and before.phase == "planned" and item["outcome"] == "unobservable":
        if after.phase != "rejected" or _business(before) != _business(after):
            failures.append("unobservable_apply_is_refused_before_any_effect")
    if (kind == "pre_write_observe" and before.phase == "planned"
            and item["outcome"] == "observable"
            and item.get("irreversible") and not before.irreversible):
        if not after.irreversible:
            failures.append("apply_time_observation_adds_irreversibility")
    if (kind == "pre_write_observe" and before.phase == "planned"
            and item["outcome"] == "observable" and before.plan_irreversible):
        # A kinder later read must not relax the plan-time verdict.
        if not after.irreversible:
            failures.append("apply_time_observation_never_relaxes_plan_irreversibility")
    if (kind == "pre_write_observe" and before.phase == "planned"
            and item["outcome"] == "observable"
            and after.executed_irreversible != bool(item.get("irreversible", False))):
        failures.append("executed_irreversible_points_come_from_the_fresh_plan")
    if (kind == "submit" and before.phase == "planned"
            and before.observed_outcome == "observable" and before.irreversible
            and not item.get("confirm_irreversible", False) and after.phase != "rejected"):
        failures.append("apply_time_irreversibility_requires_confirmation")
    if (kind == "reconcile" and before.persisted_effect == "completed"
            and before.resume_phase is None
            and item.get("per_interface") == "unobservable"
            and after.phase != "rejected"
            and len(after.reconcile_operations) > len(before.reconcile_operations)):
        key, phase = after.reconcile_operations[-1]
        if phase != "failed" or after.applied_effect != "not_started" or after.actual_effect != "not_started":
            failures.append("unobservable_per_interface_write_is_a_named_failure")
    if after.phase not in ("idle", "planned", "rejected") and after.operation_serial == 0:
        failures.append("operation_ledger_precedes_side_effects")
    return failures


def _reachable(events, max_depth=10):
    states = {initial_state(): ()}
    frontier = [initial_state()]
    for _ in range(max_depth):
        following = []
        for state in frontier:
            for item in events:
                candidate = _oracle(state, item)
                # Two operation generations suffice to exercise apply and rollback.
                if candidate.revision > 2 or candidate.operation_serial > 2:
                    continue
                # Diagnostic reasons do not affect future behavior outside applying.
                if candidate.phase != "applying":
                    candidate = replace(candidate, reason="")
                if candidate not in states:
                    states[candidate] = states[state] + (item,)
                    following.append(candidate)
        frontier = following
        if not frontier:
            break
    return states


def _counterexample(invariant, trace, item=None, **details):
    value = {"invariant": invariant, "trace": list(trace)}
    if item is not None:
        value["event"] = item
    value.update(details)
    return value


def check_lock_interleavings(mutants=()):
    """Branch two operators from one revision snapshot over every lock/submit order."""
    planned = step(initial_state(), {"kind": "plan", "action": "admin_up",
                                    "key": "key-1", "expected_revision": 0}, mutants)
    requests = tuple({"kind": kind, "operator": operator, **fields}
                     for operator in OPERATORS
                     for kind, fields in (("lock", {}),
                                          ("submit", {"valid": True, "cas_match": True,
                                                      "action": "admin_up"})))
    failures = []
    schedules = 0
    max_commits = 0
    for order in itertools.permutations(requests):
        state = planned
        trace = []
        accepted = []
        for item in order:
            before = state
            state = step(state, item, mutants)
            trace.append(item)
            if item["kind"] == "submit" and before.phase == "planned" and state.phase == "accepted":
                accepted.append(item["operator"])
        commits = 0
        if state.phase == "accepted":
            state = step(state, {"kind": "accept_save", "outcome": "ok"}, mutants)
            state = step(state, {"kind": "desired_save", "outcome": "ok"}, mutants)
            commits = int(state.revision == 1 and state.persisted_effect == "completed")
        schedules += 1
        max_commits = max(max_commits, len(accepted))
        if len(set(accepted)) > 1 or commits > 1:
            failures.append(_counterexample("same_revision_operators_cannot_both_commit", trace,
                                            accepted=accepted, commits=commits))
    # A late operator retains the stale read snapshot and must fail CAS after commit.
    committed = step(planned, {"kind": "lock", "operator": OPERATORS[0]}, mutants)
    committed = step(committed, {"kind": "submit", "operator": OPERATORS[0], "valid": True,
                                 "cas_match": True, "action": "admin_up"}, mutants)
    committed = step(committed, {"kind": "accept_save", "outcome": "ok"}, mutants)
    committed = step(committed, {"kind": "desired_save", "outcome": "ok"}, mutants)
    stale = replace(committed, phase="planned", lock_owner=None, reason="")
    stale = step(stale, {"kind": "lock", "operator": OPERATORS[1]}, mutants)
    stale = step(stale, {"kind": "submit", "operator": OPERATORS[1], "valid": True,
                         "cas_match": True, "action": "admin_up"}, mutants)
    if stale.phase != "rejected" or stale.reason != "revision-conflict":
        failures.append(_counterexample("stale_revision_cannot_commit_after_lock_release", (),
                                        commits=0, actual=stale.__dict__))
    return {"schedules": schedules, "max_commits": max_commits, "counterexamples": failures}


_REACHABLE_CACHE = {}


def _model_space():
    # The event vocabulary is fixed; all mutants share the same oracle state space.
    key = tuple(sorted((kind, tuple(sorted(fields))) for kind, fields in (
        ("actions", ACTIONS), ("phases", PHASES))))
    if key not in _REACHABLE_CACHE:
        events = event_space()
        _REACHABLE_CACHE[key] = (events, _reachable(events))
    return _REACHABLE_CACHE[key]


def event_exercises_mutant(mutant, item):
    """Return the finite event slice that can expose one mutant.

    The unmutated model still checks every reachable state/event pair. Mutant
    checks reuse that reachable-state set but visit only each mutant's trigger
    seam, avoiding a second full Cartesian product for every mutant.
    """
    kind = item["kind"]
    outcome = item.get("outcome")
    if mutant == "ack-is-applied":
        return kind == "write" and outcome == "ok"
    if mutant == "cas-after-write":
        return kind == "submit" and item.get("valid") is True
    if mutant == "auto-rollback":
        return kind == "write" and outcome == "fail"
    if mutant == "lost-response-replay":
        return kind == "replay"
    if mutant == "readback-failure-success":
        return kind == "readback" and outcome == "unobservable"
    if mutant == "persist-failure-success":
        return kind == "desired_save" and outcome != "ok"
    if mutant == "compensation-failure-success":
        return kind == "compensate" and outcome != "ok"
    if mutant == "rollback-without-reconcile":
        return kind == "rollback" and item.get("cas_match") is True
    if mutant in ("skip-lock-check", "lock-without-cas", "confirm-irreversible-ignored"):
        return kind == "submit" and item.get("valid") is True
    if mutant == "idempotency-plan-conflict-ignored":
        return kind == "plan"
    if mutant == "reconcile-no-convergence":
        return (kind == "reconcile" and item["initial"] != "unobservable"
                and item["write"] == "ok" and item["final"] == "consistent")
    if mutant == "self-lock-allowed":
        return kind == "lock"
    if mutant == "action-mismatch-write":
        return kind == "write" and outcome == "ok" and item.get("action") is not None
    if mutant == "ipv4-add-deletes":
        return kind == "write" and outcome == "ok" and item.get("action") == "ipv4_add"
    if mutant == "ack-unknown-as-success":
        return kind == "write" and outcome in ("unknown", "ack_unknown")
    if mutant == "reconcile-partial-not-returned":
        return (kind == "reconcile" and item["initial"] == "drift"
                and item["write"] == "partial")
    if mutant == "reconcile-key-reused":
        # Only an unconfirmed-but-clear reconcile can reach the key derivation;
        # the other dimensions are already covered by the full matrix.
        return (kind == "reconcile" and item.get("key") is None
                and item.get("per_interface") == "clear"
                and item.get("confirm_irreversible") is True)
    if mutant == "applied-without-observed-filter":
        return kind == "get_config"
    if mutant == "ipv4-admin-up-allowed":
        return kind == "plan" and item.get("action") in ("ipv4_add", "ipv4_replace") and item.get("admin_up") is not None
    if mutant == "reconcile-confirm-ignored":
        return (kind == "reconcile" and item.get("confirm_irreversible") is False
                and item["initial"] == "drift" and item["write"] == "ok"
                and item["final"] == "consistent"
                and item.get("key") in ("reconcile-if-eth0-op-1", "reconcile-if-eth0-op-2"))
    if mutant == "plan-irreversibility-stale":
        # Only a fresh read that reveals an unpredicted irreversible step can
        # expose a verdict that ignores the read.
        return (kind == "pre_write_observe" and item["outcome"] == "observable"
                and item.get("irreversible") is True)
    if mutant == "observe-failure-as-reversible":
        return kind == "pre_write_observe" and item["outcome"] == "unobservable"
    if mutant == "reconcile-prescan-vouches-for-peer":
        # The mutant only diverges when confirmation is missing, which is
        # exactly the case the invariant forbids.
        return (kind == "reconcile" and item.get("per_interface") == "irreversible"
                and item.get("confirm_irreversible") is False)
    if mutant == "unknown-effect-left-running":
        return kind == "pre_write_observe" and item["outcome"] == "unobservable"
    return False


def check_model(differential=True, mutants=(), event_filter=None,
                run_matrix=False):
    events, states = _model_space()
    if event_filter is not None:
        events = [item for item in events if event_filter(item)]
    lock_windows = check_lock_interleavings(mutants)
    counterexamples = list(lock_windows["counterexamples"])
    violated = {item["invariant"] for item in counterexamples}
    transitions = 0
    mismatches = 0
    phase_counts = {phase: 0 for phase in PHASES}
    event_counts = {}
    sample_limit = None
    if not differential:
        counterexamples.append({"invariant": DISABLED_DIFFERENTIAL, "reason": "mandatory"})
        violated.add(DISABLED_DIFFERENTIAL)
        if not run_matrix:
            sample_limit = DISABLED_SAMPLE_PAIRS
    for state, trace in states.items():
        phase_counts[state.phase] += 1
        for item in events:
            if sample_limit is not None and transitions >= sample_limit:
                break
            transitions += 1
            event_counts[item["kind"]] = event_counts.get(item["kind"], 0) + 1
            expected = _oracle(state, item)
            actual = step(state, item, mutants=mutants)
            if actual != expected:
                mismatches += 1
                violated.add("model_matches_independent_oracle")
                if len(counterexamples) < 200:
                    counterexamples.append(_counterexample(
                        "model_matches_independent_oracle", trace, item,
                        expected=expected.__dict__, actual=actual.__dict__))
            for invariant in check_invariants(state, item, actual):
                violated.add(invariant)
                if len(counterexamples) < 200:
                    counterexamples.append(_counterexample(invariant, trace, item,
                                                           expected=expected.__dict__, actual=actual.__dict__))
    violated = sorted(violated)
    return {
        "schema_version": 1,
        "status": "failed" if counterexamples else "passed",
        "method": "bounded reachability plus exhaustive reachable-state/event differential matrix",
        "scope": "network operation contract; not a Rust, kernel, crash-consistency or fsync proof",
        "coverage": {
            "phases": list(PHASES), "actions": list(ACTIONS),
            "event_kinds": sorted(event_counts),
            "event_payloads": len(events), "reachable_states": len(states),
            "reachable_phases": [phase for phase, count in phase_counts.items() if count],
            "state_counts": phase_counts, "max_depth": 10,
            "state_event_pairs": transitions, "event_checks": event_counts,
            "declared_state_event_pairs": len(states) * len(events),
            "counterexamples_retained": len(counterexamples),
            "matrix": ({"walked": True, "reason": "every reachable pair visited"}
                       if sample_limit is None else
                       {"walked": False,
                        "reason": ("differential disabled: refused after a bounded "
                                   f"sample of {DISABLED_SAMPLE_PAIRS} pairs"),
                        "sampled_pairs": transitions}),
            "lock_windows": {"schedules": lock_windows["schedules"],
                             "max_accepted_operators": lock_windows["max_commits"]},
            "differential": {"enabled": differential, "pairs": transitions,
                             "mismatches": mismatches, "mutants": list(mutants)},
        },
        "invariants": {name: name not in violated for name in (
            "rejected_or_plan_has_no_business_effects", "idempotent_replay_changes_record",
            "applied_requires_durable_persistence_and_readback",
            "apply_failure_does_not_revert_persisted_desired",
            "failed_requires_confirmed_compensation", "recovery_terminal_must_be_durable",
            "unknown_must_not_claim_new_success", "failed_result_persistence_claims_durable_success",
            "failed_accept_persistence_must_stop_before_apply",
            "failed_desired_persistence_must_stop_before_apply",
            "rollback_is_new_durable_desired_revision",
            "rollback_must_not_claim_effects_before_reconcile",
            "contended_lock_has_no_business_effects", "submit_requires_owned_lock",
            "durable_commit_releases_lock",
            "cas_read_check_write_window_uses_current_revision",
            "irreversible_apply_requires_confirmation", "action_is_declared_and_consistent",
            "write_action_matches_plan", "ipv4_add_preserves_existing_addresses",
            "unknown_ack_is_not_success_or_compensation",
            "reconcile_key_is_stable_and_unique_per_operation",
            "partial_reconcile_remains_in_returned_operations",
            "applied_is_filtered_by_later_observation",
            "applied_contains_only_confirmed_explicit_addresses",
            "observed_contains_full_effective_address_set",
            "reconcile_converges_after_confirmed_readback",
            "same_revision_operators_cannot_both_commit",
            "stale_revision_cannot_commit_after_lock_release",
            "unobservable_apply_is_refused_before_any_effect",
            "apply_time_observation_adds_irreversibility",
            "apply_time_observation_never_relaxes_plan_irreversibility",
            "executed_irreversible_points_come_from_the_fresh_plan",
            "apply_time_irreversibility_requires_confirmation",
            "unobservable_per_interface_write_is_a_named_failure",
            "operation_ledger_precedes_side_effects", "model_matches_independent_oracle",
            "differential_disabled")},
        "counterexamples": counterexamples,
    }


def audit_mutants(mutants=None):
    """Walk every declared mutant's full trigger seam and report the kill status.

    The gate kills each mutant on its own filtered seam (`--mutant`), which is
    existential: the first divergence is the whole verdict. This walks the same seam
    with no early stop and reports, per mutant, how many mismatching pairs the full
    seam contains -- the evidence `make formal-audit` adds for the network model so
    "every mutant is killed" is not only a first-witness claim.
    """
    audit = []
    for mutant in (MUTANTS if mutants is None else tuple(mutants)):
        report = check_model(mutants=(mutant,),
                             event_filter=lambda item, mutant=mutant:
                                 event_exercises_mutant(mutant, item))
        audit.append({"mutant": mutant,
                      "status": report["status"],
                      "pairs": report["coverage"]["state_event_pairs"],
                      "mismatches": report["coverage"]["differential"]["mismatches"],
                      "first_counterexample": report["counterexamples"][0]
                      if report["counterexamples"] else None})
    return {"schema_version": SCHEMA_VERSION,
            "status": "passed" if all(item["status"] == "failed" and item["mismatches"]
                                      for item in audit) else "failed",
            "method": "full-seam mutant audit (no early stop)",
            "scope": "every declared mutant of the network operation model",
            "mutants": len(audit),
            "killed": sum(1 for item in audit if item["status"] == "failed"),
            "mutant_verdict_sha256": hashlib.sha256(
                json.dumps([(item["mutant"], item["status"], item["mismatches"])
                            for item in audit], sort_keys=True,
                           ensure_ascii=False).encode("utf-8")).hexdigest(),
            "audit": audit}


def _producer():
    """Provenance of this report: exactly which model source produced it.

    The `verify-formal` recipe writes the report to `--output` and the suite re-reads
    it instead of walking the 21.45M-pair matrix a second time (216.1s in the suite
    before this existed). That reuse is only sound while the artifact provably came
    from the source under test, so the source digest travels with the report and a
    reader -- or the suite -- refuses a stale or foreign file rather than silently
    accepting another build's answer. This is the same contract the LAN model uses
    (`tools/lan_operation_formal.py::_producer`).
    """
    return {"source": "tools/network_operation_formal.py",
            "source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "python": sys.version.split()[0],
            "schema_version": SCHEMA_VERSION}


def _emit(document, output=None):
    """Print the report, and mirror the exact same bytes to `--output`.

    Printing first keeps the make log unchanged; the file is written through a
    temporary name so a failed run cannot leave a half-written artifact that a later
    reader would accept.
    """
    document = {**document, "producer": _producer()}
    text = json.dumps(document, indent=2, ensure_ascii=False)
    print(text)
    if output is not None:
        path = Path(output)
        path.parent.mkdir(parents=True, exist_ok=True)
        temporary = path.with_name(path.name + ".tmp")
        temporary.write_text(text + "\n", encoding="utf-8")
        temporary.replace(path)
    return 0 if document["status"] == "passed" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disable-differential", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--mutant", action="append", choices=MUTANTS, default=[], help=argparse.SUPPRESS)
    parser.add_argument("--output", type=Path, default=None, help=argparse.SUPPRESS)
    parser.add_argument("--walk-disabled-matrix", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--audit-mutants", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.audit_mutants:
        return _emit(audit_mutants(), args.output)
    report = check_model(differential=not args.disable_differential,
                         mutants=args.mutant,
                         run_matrix=args.walk_disabled_matrix)
    return _emit(report, args.output)


if __name__ == "__main__":
    sys.exit(main())
