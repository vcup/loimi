//! Exhaustive orchestration model and independent runner differential.
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ORDER: [&str; 4] = ["static", "integration", "build", "vm"];
const OUTCOMES: [&str; 6] = [
    "passed",
    "failed",
    "unavailable",
    "skipped",
    "blocked",
    "not_run",
];
type Vector = [&'static str; ORDER.len()];
type Required = [bool; ORDER.len()];

fn oracle(values: &[&str]) -> &'static str {
    for (status, causes) in [
        ("failed", &["failed", "skipped"][..]),
        ("blocked", &["blocked", "not_run"][..]),
        ("unavailable", &["unavailable"][..]),
    ] {
        if causes.iter().any(|cause| values.contains(cause)) {
            return status;
        }
    }
    if !values.is_empty() && values.iter().all(|v| *v == "passed") {
        "passed"
    } else {
        "blocked"
    }
}

fn simulate(mut vector: Vector, required: Required) -> &'static str {
    if let Some(i) = (0..ORDER.len()).find(|&i| required[i] && vector[i] != "passed") {
        vector[i + 1..].fill("not_run");
    }
    oracle(&vector)
}

fn run_checks(vector: Vector, required: Required, divergent: bool) -> Vector {
    let mut stopped = false;
    std::array::from_fn(|i| {
        if stopped {
            return "not_run";
        }
        let outcome = if divergent && vector[i] == "passed" {
            "blocked"
        } else {
            vector[i]
        };
        stopped = required[i] && outcome != "passed";
        outcome
    })
}

fn aggregate_checks(results: &[&str], allow_skip: bool) -> &'static str {
    if results.contains(&"failed") || (!allow_skip && results.contains(&"skipped")) {
        "failed"
    } else if results.contains(&"blocked") || results.contains(&"not_run") {
        "blocked"
    } else if results.contains(&"unavailable") {
        "unavailable"
    } else if !results.is_empty() && results.iter().all(|s| *s == "passed") {
        "passed"
    } else {
        "blocked"
    }
}

fn model(required: Required, divergent: bool, differential: bool) -> Value {
    let mut counterexamples = Vec::new();
    if !differential {
        counterexamples.push(json!({"invariant":"differential_disabled", "reason":"differential checking is mandatory"}));
    }
    let mut terminals = BTreeMap::new();
    let mut mismatches = 0;
    let mut transitions = 0;
    let vectors = OUTCOMES.len().pow(ORDER.len() as u32);
    for mut index in 0..vectors {
        // Match product order, with the final check varying fastest.
        let mut vector = [""; ORDER.len()];
        for value in vector.iter_mut().rev() {
            *value = OUTCOMES[index % OUTCOMES.len()];
            index /= OUTCOMES.len();
        }
        let modeled = simulate(vector, required);
        let values = run_checks(vector, required, divergent);
        let real = aggregate_checks(&values, false);
        *terminals.entry(modeled).or_insert(0) += 1;
        transitions += 1;
        if differential && modeled != real {
            mismatches += 1;
            counterexamples.push(json!({"invariant":"model_matches_real_runner", "outcomes":vector,"modeled":modeled,"real":real}));
        }
        let expected = oracle(&values);
        if real != expected {
            counterexamples.push(json!({"invariant":"any_failure_fails_evidence", "outcomes":vector,"expected":expected,"actual":real}));
        }
        for i in 0..ORDER.len() {
            if required[i] && values[i] != "passed" {
                let suffix = &values[i + 1..];
                if suffix.iter().any(|v| *v != "not_run") {
                    counterexamples.push(json!({"invariant":"required_failure_stops_execution", "outcomes":vector,"actual_suffix":suffix}));
                }
                break;
            }
        }
        if values.contains(&"skipped") && real == "passed" {
            counterexamples.push(json!({"invariant":"skip_not_allowed", "outcomes":vector,"expected":"failed","actual":real}));
        }
    }
    let holds = |name: &str| !counterexamples.iter().any(|e| e["invariant"] == name);
    json!({
        "schema_version":1,"status":if counterexamples.is_empty(){"passed"}else{"failed"},
        "order":ORDER,"method":"exhaustive enumeration with independent priority-table oracle",
        "coverage":{
            "outcome_space":OUTCOMES,"domains":ORDER.len(),
            "outcome_vectors":vectors,"transitions":transitions,"terminals":terminals,
            "differential":{"enabled":differential,"vectors":vectors,"mismatches":mismatches},
        },
        "invariants":{
            "required_failure_stops_execution": holds("required_failure_stops_execution"),
            "any_failure_fails_evidence": holds("any_failure_fails_evidence"),
            "skip_not_allowed": holds("skip_not_allowed"),
            "model_matches_real_runner": holds("model_matches_real_runner"),
            "differential_enabled": differential,
        },
        "counterexamples":counterexamples,
    })
}

pub fn check() -> Result<Value, String> {
    let document: Value = serde_json::from_str(include_str!("../../../config/verification.json"))
        .map_err(|error| error.to_string())?;
    let mut required = [false; ORDER.len()];
    for (i, kind) in ORDER.iter().enumerate() {
        required[i] = document["checks"][kind]["required"]
            .as_bool()
            .ok_or_else(|| format!("invalid checks.{kind}.required"))?;
    }
    let mut report = model(required, false, true);
    if report["status"] != "passed" {
        return Err(report.to_string());
    }
    for (name, divergent, differential, invariant) in [
        ("divergent_runner", true, true, "model_matches_real_runner"),
        ("disable_differential", false, false, "differential_enabled"),
    ] {
        let mutant = model(required, divergent, differential);
        if mutant["status"] != "failed" || mutant["invariants"][invariant] != false {
            return Err(format!("signature: undetected mutant {name}"));
        }
        report["mutants"][name] = mutant;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_only_on_required_nonpass() {
        let vector = ["unavailable", "passed", "blocked", "failed"];
        assert_eq!(
            run_checks(vector, [false, true, true, true], false),
            ["unavailable", "passed", "blocked", "not_run"]
        );
        assert_eq!(simulate(vector, [false; 4]), "failed");
        assert_eq!(aggregate_checks(&["skipped"], true), "blocked");
        assert_eq!(aggregate_checks(&[], false), "blocked");
    }

    #[test]
    fn differential_for_all_required_masks() {
        for mask in 0..1usize << ORDER.len() {
            let required = std::array::from_fn(|i| mask & (1 << i) != 0);
            let report = model(required, false, true);
            assert_eq!(report["counterexamples"], json!([]));
            assert_eq!(report["coverage"]["transitions"], 1296);
        }
    }

    #[test]
    fn both_mutants_are_observable() {
        let report = check().unwrap();
        let divergent = &report["mutants"]["divergent_runner"];
        let examples = divergent["counterexamples"].as_array().unwrap();
        assert_eq!(
            examples[0]["outcomes"],
            json!(["passed", "passed", "passed", "passed"])
        );
        assert_eq!(
            divergent["coverage"]["differential"]["mismatches"],
            examples.len()
        );
        assert_eq!(
            report["mutants"]["disable_differential"]["counterexamples"][0]["invariant"],
            "differential_disabled"
        );
    }
}
