#!/usr/bin/env python3
"""Exhaustively check orchestration against an independent priority-table oracle."""

import argparse
import itertools
import json
import sys
from pathlib import Path

from verify import ContractError, KINDS, ROOT, SCHEMA_VERSION, aggregate_checks, load_contract, run_checks

OUTCOMES = ("passed", "failed", "unavailable", "skipped", "blocked", "not_run")
# Independent normative priority table; this module never reuses aggregate_checks
# to compute expected values.
ORACLE_PRIORITY = (
    ("failed", lambda values: "failed" in values or "skipped" in values),
    ("blocked", lambda values: "blocked" in values or "not_run" in values),
    ("unavailable", lambda values: "unavailable" in values),
    ("passed", lambda values: bool(values) and all(value == "passed" for value in values)),
)


def oracle_terminal(values):
    for status, predicate in ORACLE_PRIORITY:
        if predicate(values):
            return status
    return "blocked"


def _simulate(checks, vector):
    executed = []
    for index, (check, outcome) in enumerate(zip(checks, vector)):
        executed.append(outcome)
        if check["required"] and outcome != "passed":
            executed.extend(["not_run"] * (len(checks) - index - 1))
            break
    return oracle_terminal(executed), executed


def check_model(document, divergent_runner=False, differential=True):
    checks = [{"kind": kind, "required": document["checks"][kind]["required"]} for kind in KINDS]
    vectors = list(itertools.product(OUTCOMES, repeat=len(checks)))
    counterexamples = []
    if not differential:
        counterexamples.append({"invariant": "differential_disabled", "reason": "differential checking is mandatory"})
    transitions = []
    terminals = {}
    differential_mismatches = 0
    for vector in vectors:
        modeled, executed = _simulate(checks, vector)
        outcomes = dict(zip(KINDS, vector))

        def executor(check):
            outcome = outcomes[check["kind"]]
            if divergent_runner and outcome == "passed":
                outcome = "blocked"
            return {"status": outcome}

        real_results = run_checks(document, executor=executor)
        real = aggregate_checks(real_results)
        terminals[modeled] = terminals.get(modeled, 0) + 1
        transitions.append({"outcomes": list(vector), "executed": executed, "terminal": modeled})
        if differential and modeled != real:
            differential_mismatches += 1
            counterexamples.append({"invariant": "model_matches_real_runner", "outcomes": list(vector),
                                    "modeled": modeled, "real": real})

        real_values = [item["status"] for item in real_results]
        if real != oracle_terminal(real_values):
            counterexamples.append({"invariant": "any_failure_fails_evidence", "outcomes": list(vector),
                                    "expected": oracle_terminal(real_values), "actual": real})
        for index, check in enumerate(checks):
            if check["required"] and real_values[index] != "passed":
                if any(value != "not_run" for value in real_values[index + 1:]):
                    counterexamples.append({"invariant": "required_failure_stops_execution",
                                            "outcomes": list(vector), "actual_suffix": real_values[index + 1:]})
                break
        if "skipped" in real_values and real == "passed":
            counterexamples.append({"invariant": "skip_not_allowed", "outcomes": list(vector),
                                    "expected": "failed", "actual": real})

    violated = {item["invariant"] for item in counterexamples}
    return {
        "schema_version": SCHEMA_VERSION,
        "status": "failed" if counterexamples else "passed",
        "order": list(KINDS),
        "method": "exhaustive enumeration with independent priority-table oracle",
        "coverage": {
            "outcome_space": list(OUTCOMES), "domains": len(checks),
            "outcome_vectors": len(vectors), "transitions": len(transitions),
            "terminals": terminals,
            "differential": {"enabled": differential, "vectors": len(vectors),
                             "mismatches": differential_mismatches},
        },
        "invariants": {
            "required_failure_stops_execution": "required_failure_stops_execution" not in violated,
            "any_failure_fails_evidence": "any_failure_fails_evidence" not in violated,
            "skip_not_allowed": "skip_not_allowed" not in violated,
            "model_matches_real_runner": "model_matches_real_runner" not in violated,
            "differential_enabled": differential,
        },
        "counterexamples": counterexamples,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=ROOT / "config" / "verification.json")
    parser.add_argument("--divergent-runner", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--disable-differential", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    try:
        report = check_model(load_contract(args.config), divergent_runner=args.divergent_runner,
                             differential=not args.disable_differential)
    except (ContractError, OSError) as error:
        print(f"formal_check: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
