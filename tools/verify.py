#!/usr/bin/env python3
"""Plan, run, and report the verification contract in config/verification.json.

This module intentionally uses only the Python standard library.  The JSON file
is the public contract; commands are executed in repository root order.
"""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KINDS = ("static", "formal", "build", "vm")
SCHEMA_VERSION = 1
PRODUCTION_REVIEW_MANIFEST = "config/review-manifest.json"
PRODUCTION_CANDIDATE_RECEIPT = "artifacts/review/candidate.json"
PRODUCTION_VERSION_FILE = "VERSION"
CANDIDATE_VERSION_PATTERN = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:[-+][0-9A-Za-z.-]+)?$")
VERSION_LABEL_PREFIX = "v"
CANDIDATE_DIFF_EXCLUDES = (
    PRODUCTION_REVIEW_MANIFEST,
    "docs/product/v0.1.0-release-record.md",
    "docs/research/v0.1.0-review-record.md",
)


class ContractError(ValueError):
    """The verification document does not satisfy its public schema."""


def load_contract(path, allow_manifest_override=False):
    try:
        document = json.loads(Path(path).read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ContractError(f"verification config not found: {path}") from error
    except json.JSONDecodeError as error:
        raise ContractError(f"invalid verification JSON: {error}") from error
    validate_contract(document, allow_manifest_override=allow_manifest_override)
    return document


def _model_name(model):
    if isinstance(model, str):
        return model
    if isinstance(model, dict) and isinstance(model.get("provider"), str) and isinstance(model.get("model"), str):
        return f"{model['provider']}/{model['model']}"
    raise ContractError("models entries must be provider/model strings or {provider, model}")


def validate_contract(document, allow_manifest_override=False):
    if not isinstance(document, dict):
        raise ContractError("verification config must be an object")
    if document.get("schema_version") != SCHEMA_VERSION:
        raise ContractError(f"schema_version must be {SCHEMA_VERSION}")
    models = document.get("models")
    if not isinstance(models, dict):
        raise ContractError("models must be an object")
    for role in ("frontend_design", "implementation"):
        if role not in models:
            raise ContractError(f"models.{role} is required")
        _model_name(models[role])
    reviews = models.get("independent_review")
    if not isinstance(reviews, list) or not reviews:
        raise ContractError("models.independent_review must be a non-empty array")
    review_names = [_model_name(item) for item in reviews]
    required_reviews = document.get("required_review_models")
    if not isinstance(required_reviews, list) or not required_reviews:
        raise ContractError("required_review_models must be a non-empty array")
    if not all(isinstance(item, str) and "/" in item for item in required_reviews):
        raise ContractError("required_review_models must contain provider/model strings")
    if len(required_reviews) != len(set(required_reviews)):
        raise ContractError("required_review_models must not contain duplicates")
    if not set(required_reviews).issubset(review_names):
        raise ContractError("required_review_models must be a non-empty subset of models.independent_review")

    checks = document.get("checks")
    if not isinstance(checks, dict):
        raise ContractError("checks must be an object keyed by domain")
    for kind in KINDS:
        check = checks.get(kind)
        if not isinstance(check, dict):
            raise ContractError(f"checks.{kind} is required")
        if not isinstance(check.get("required"), bool):
            raise ContractError(f"checks.{kind}.required must be boolean")
        if check["required"] is not True:
            raise ContractError(f"checks.{kind}.required must be true")
        command = check.get("command")
        if not isinstance(command, list) or not command or not all(isinstance(part, str) and part for part in command):
            raise ContractError(f"checks.{kind}.command must be a non-empty string array")
        if command != ["make", f"verify-{kind}"]:
            raise ContractError(f"checks.{kind}.command must be exactly make verify-{kind}")
        timeout = check.get("timeout_seconds")
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or timeout <= 0:
            raise ContractError(f"checks.{kind}.timeout_seconds must be positive")
    policy = document.get("makefile_policy")
    if not isinstance(policy, dict) or not isinstance(policy.get("domains"), list):
        raise ContractError("makefile_policy.domains must be an array")
    if policy.get("first_class") is not True:
        raise ContractError("makefile_policy.first_class must be true")
    evidence = document.get("evidence_policy")
    if not isinstance(evidence, dict) or evidence.get("format") != "json":
        raise ContractError("evidence_policy.format must be json")
    if not isinstance(evidence.get("required_fields"), list):
        raise ContractError("evidence_policy.required_fields must be an array")
    required_fields = {"schema_version", "status", "checks", "counterexamples", "review"}
    if not required_fields.issubset(evidence["required_fields"]):
        raise ContractError("evidence_policy.required_fields must include schema_version/status/checks/counterexamples/review")
    if evidence.get("allow_skip") is not False:
        raise ContractError("evidence_policy.allow_skip must be false")
    if evidence.get("fail_closed") is not True:
        raise ContractError("evidence_policy.fail_closed must be true")
    review = document.get("review_policy")
    if not isinstance(review, dict):
        raise ContractError("review_policy is required")
    if not isinstance(review.get("manifest"), str):
        raise ContractError("review_policy.manifest must be a path string")
    if review["manifest"] != PRODUCTION_REVIEW_MANIFEST and not allow_manifest_override:
        raise ContractError(f"review_policy.manifest must be {PRODUCTION_REVIEW_MANIFEST}")
    if not isinstance(review.get("required_models"), list) or not all(
            isinstance(model, str) for model in review["required_models"]):
        raise ContractError("review_policy.required_models must be a string array")
    if review.get("require_approved") is not True:
        raise ContractError("review_policy.require_approved must be true")
    if set(review["required_models"]) != set(required_reviews):
        raise ContractError("review_policy.required_models must match required_review_models")
    if len(review["required_models"]) != len(set(review["required_models"])):
        raise ContractError("review_policy.required_models must not contain duplicates")


def build_plan(document):
    return {
        "schema_version": SCHEMA_VERSION,
        "config": "config/verification.json",
        "order": list(KINDS),
        "checks": [
            {
                "kind": kind,
                "required": document["checks"][kind]["required"],
                "command": document["checks"][kind]["command"],
                "timeout_seconds": document["checks"][kind]["timeout_seconds"],
            }
            for kind in KINDS
        ],
    }


def _dependency_available(command):
    executable = command[0]
    if "/" in executable:
        path = Path(executable)
        if not path.is_absolute():
            path = ROOT / path
        return path.is_file() and os.access(path, os.X_OK)
    return shutil.which(executable) is not None


def _json_results(stdout):
    if not isinstance(stdout, str):
        return []
    decoder = json.JSONDecoder()
    results = []
    offset = 0
    while True:
        start = stdout.find("{", offset)
        if start < 0:
            break
        try:
            value, length = decoder.raw_decode(stdout[start:])
        except json.JSONDecodeError:
            offset = start + 1
            continue
        if isinstance(value, dict):
            results.append(value)
        offset = start + length
    return results


def _last_json_result(stdout):
    results = _json_results(stdout)
    return results[-1] if results else None


def _formal_error(document):
    if document.get("status") != "passed":
        return "formal status is not passed"
    if document.get("counterexamples") != []:
        return "formal counterexamples are not empty"
    if "independent priority-table oracle" not in str(document.get("method", "")):
        return "formal method is not the independent priority-table oracle"
    coverage = document.get("coverage")
    if not isinstance(coverage, dict) or coverage.get("outcome_vectors") != 1296 or coverage.get("transitions") != 1296:
        return "formal coverage is incomplete"
    differential = coverage.get("differential")
    if not isinstance(differential, dict) or differential.get("enabled") is not True:
        return "formal differential is disabled"
    if differential.get("vectors") != 1296 or differential.get("mismatches") != 0:
        return "formal differential is incomplete"
    expected = {"required_failure_stops_execution", "any_failure_fails_evidence",
                "skip_not_allowed", "model_matches_real_runner", "differential_enabled"}
    invariants = document.get("invariants")
    if not isinstance(invariants, dict) or set(invariants) != expected or not all(value is True for value in invariants.values()):
        return "formal invariants are not the fixed passing set"
    return None


def _vm_error(document):
    if document.get("status") == "unavailable":
        return "unavailable"
    if document.get("status") != "passed":
        return "failed" if document.get("status") == "failed" else "blocked"
    if not isinstance(document.get("name"), str) or not document["name"]:
        return "blocked"
    if not isinstance(document.get("uri"), str) or not document["uri"]:
        return "blocked"
    boot_mode = document.get("boot_mode")
    if boot_mode not in ("image", "direct"):
        return "blocked"
    stages = document.get("stages")
    expected = ("preflight", "up", "run", "collect", "down")
    if not isinstance(stages, dict) or set(stages) != set(expected):
        return "blocked"
    if any(not isinstance(stages[name], dict) or stages[name].get("status") != "passed" for name in expected):
        return "failed"
    result = stages["run"].get("result")
    if not isinstance(result, dict):
        return "blocked"
    if boot_mode == "direct":
        if "command" in stages["run"] or "command" in result or "command" in document:
            return "blocked"
        for key in ("kernel", "initramfs"):
            if not isinstance(document.get(key), str) or not document[key].startswith("/"):
                return "blocked"
            if not re.fullmatch(r"[0-9a-f]{64}", document.get(key + "_sha256", "")):
                return "blocked"
        if not isinstance(document.get("cmdline"), str):
            return "blocked"
        required_binding = {"build_manifest", "build_manifest_sha256", "build_sources"}
        if not required_binding.issubset(document):
            return "blocked"
        manifest_path = Path(document["build_manifest"])
        try:
            manifest_bytes = manifest_path.read_bytes()
            manifest = json.loads(manifest_bytes)
            initramfs = Path(document["initramfs"])
            actual_initramfs = initramfs.read_bytes()
        except (OSError, json.JSONDecodeError) as error:
            return f"blocked: build manifest is unreadable: {error}"
        if hashlib.sha256(manifest_bytes).hexdigest() != document.get("build_manifest_sha256"):
            return "blocked"
        if manifest.get("schema_version") != 1 or manifest.get("bitwise_deterministic") is not False:
            return "blocked"
        output = manifest.get("output")
        if not isinstance(output, str) or not output:
            return "blocked"
        output_path = Path(output)
        if not output_path.is_absolute():
            output_path = manifest_path.parent / output_path
        if output_path.resolve() != initramfs.resolve():
            return "blocked"
        build_command = manifest.get("build_command")
        if isinstance(build_command, str):
            if not build_command.strip():
                return "blocked"
        elif isinstance(build_command, list):
            if not build_command or not all(isinstance(part, str) and part for part in build_command):
                return "blocked"
        else:
            return "blocked"
        toolchain = manifest.get("toolchain")
        if not isinstance(toolchain, dict) or any(
                not isinstance(toolchain.get(name), str) or not toolchain[name].strip()
                for name in ("python", "gcc", "make")):
            return "blocked"
        repository = manifest.get("repository")
        if not isinstance(repository, dict) or "head" not in repository or "dirty" not in repository:
            return "blocked"
        head = repository["head"]
        if head is not None and (not isinstance(head, str) or not re.fullmatch(r"[0-9a-f]{40}", head)):
            return "blocked"
        if not isinstance(repository["dirty"], bool):
            return "blocked"
        if manifest.get("sha256") != document.get("initramfs_sha256") or hashlib.sha256(actual_initramfs).hexdigest() != document.get("initramfs_sha256"):
            return "blocked"
        if manifest.get("bytes") != len(actual_initramfs):
            return "blocked"
        manifest_sources = manifest.get("sources")
        bound_sources = document.get("build_sources")
        if not isinstance(manifest_sources, dict) or not manifest_sources or not isinstance(bound_sources, dict) or not bound_sources:
            return "blocked"
        for name, digest in manifest_sources.items():
            matches = [value for key, value in bound_sources.items() if key == name or key.endswith("/" + name)]
            if not matches or matches[-1] != digest:
                return "blocked"
        required = {"stages", "mask", "expected_mask", "valid", "errors", "marker", "marker_contract"}
        if not required.issubset(result):
            return "blocked"
        names = [("LOIMI_STAGE_STATIC_EXIT", 1), ("LOIMI_STAGE_FORMAL_EXIT", 2), ("LOIMI_STAGE_BUILD_EXIT", 4)]
        if not isinstance(result["stages"], list) or len(result["stages"]) != 3:
            return "blocked"
        computed_mask = 0
        for item, (name, bit) in zip(result["stages"], names):
            if not isinstance(item, dict) or item.get("name") != name or item.get("bit") != bit:
                return "blocked"
            if isinstance(item.get("exit_code"), bool) or not isinstance(item.get("exit_code"), int):
                return "blocked"
            if item["exit_code"] != 0:
                computed_mask |= bit
        for key in ("mask", "expected_mask"):
            if isinstance(result.get(key), bool) or not isinstance(result.get(key), int):
                return "blocked"
        run_exit = stages["run"].get("exit_code", result.get("exit_code", 0))
        if isinstance(run_exit, bool) or not isinstance(run_exit, int):
            return "blocked"
        if result["mask"] != result["expected_mask"] or result["mask"] != computed_mask or computed_mask != 0:
            return "failed"
        if result["valid"] is not True or result["errors"] != []:
            return "failed"
        if result["marker"] != "LOIMI_VM_RESULT=0" or "failure-mask" not in result["marker_contract"]:
            return "blocked"
    elif result.get("exit_code") != 0 or isinstance(result.get("exit_code"), bool) or not isinstance(result.get("exit_code"), int):
        return "failed"
    if stages["run"].get("exit_code", result.get("exit_code", 0)) != 0:
        return "failed"
    cleanup = document.get("cleanup")
    if not isinstance(cleanup, dict) or cleanup.get("collect") != "passed" or cleanup.get("down") != "passed":
        return "blocked"
    if cleanup.get("completed") is not True or stages["down"].get("postcheck") != "passed":
        return "blocked"
    if document.get("partial_cleanup") is not False:
        return "blocked"
    return None


def execute_check(check):
    started = datetime.now(timezone.utc).isoformat()
    clock = time.monotonic()
    result = {
        "kind": check["kind"], "required": check["required"],
        "command": check["command"], "started_at": started,
    }
    if not _dependency_available(check["command"]):
        result.update(status="unavailable", exit_code=None, reason="dependency is not installed or not executable")
        result["duration_seconds"] = round(time.monotonic() - clock, 6)
        return result
    process = None
    try:
        process = subprocess.Popen(
            check["command"], cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        stdout, stderr = process.communicate(timeout=check["timeout_seconds"])
    except subprocess.TimeoutExpired:
        cleanup = {"process_group_killed": False, "signal": "SIGTERM", "escalated_to_sigkill": False}
        try:
            os.killpg(process.pid, signal.SIGTERM)
            cleanup["process_group_killed"] = True
            stdout, stderr = process.communicate(timeout=180)
        except subprocess.TimeoutExpired:
            cleanup["escalated_to_sigkill"] = True
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            stdout, stderr = process.communicate()
        result.update(
            status="failed", exit_code=process.returncode, stdout=stdout, stderr=stderr,
            reason=f"timed out after {check['timeout_seconds']} seconds", cleanup=cleanup,
        )
        result["duration_seconds"] = round(time.monotonic() - clock, 6)
        return result
    except OSError as error:
        result.update(status="unavailable", exit_code=None, reason=f"execution environment unavailable: {error}")
        result["duration_seconds"] = round(time.monotonic() - clock, 6)
        return result
    result.update(exit_code=process.returncode, stdout=stdout, stderr=stderr)
    result["duration_seconds"] = round(time.monotonic() - clock, 6)
    if check["kind"] == "vm":
        documents = _json_results(stdout)
        summaries = [item for item in documents if "stages" in item and "boot_mode" in item]
        if summaries:
            error = _vm_error(summaries[-1])
            if error == "unavailable":
                result.update(status="unavailable", reason=summaries[-1].get("reason", "VM environment unavailable"))
            elif error == "failed" or (process.returncode != 0 and error is None):
                result.update(status="failed", reason="VM lifecycle contains a failed stage or contradictory exit")
            elif error:
                result.update(status="blocked", reason=f"VM lifecycle signature is incomplete: {error}")
            else:
                result["status"] = "passed"
        else:
            structured_status = documents[-1].get("status") if documents else None
            if structured_status == "unavailable":
                result.update(status="unavailable", reason=documents[-1].get("reason", "VM environment unavailable"))
            elif structured_status in ("planned", "blocked", "not_run", "failed") or process.returncode != 0:
                result.update(status="blocked", reason="VM command has no complete signed lifecycle summary")
            else:
                result.update(status="blocked", reason="VM command returned no signable lifecycle summary")
    elif check["kind"] == "formal":
        formal_result = _last_json_result(stdout)
        error = _formal_error(formal_result) if formal_result else "formal result is missing"
        if process.returncode != 0 or error == "formal status is not passed":
            result.update(status="failed", reason=error or f"command exited with {process.returncode}")
        elif error:
            result.update(status="blocked", reason=error)
        else:
            result["status"] = "passed"
    elif process.returncode == 0:
        result["status"] = "passed"
    else:
        result.update(status="failed", reason=f"command exited with {process.returncode}")
    return result


def run_checks(document, executor=None):
    results = []
    stopped = False
    executor = executor or execute_check
    for check in build_plan(document)["checks"]:
        if stopped:
            results.append({
                "kind": check["kind"], "required": check["required"],
                "command": check["command"], "status": "not_run",
                "exit_code": None, "reason": "an earlier required check did not pass",
            })
            continue
        result = executor(check)
        results.append(result)
        if check["required"] and result["status"] != "passed":
            stopped = True
    return results


def aggregate_checks(results, allow_skip=False):
    statuses = {item["status"] for item in results}
    if "failed" in statuses or ("skipped" in statuses and not allow_skip):
        return "failed"
    if "blocked" in statuses or "not_run" in statuses:
        return "blocked"
    if "unavailable" in statuses:
        return "unavailable"
    return "passed" if statuses == {"passed"} else "blocked"


def _anchor_exists(text, anchor):
    if re.search(rf"\b(?:id|name)=[\"']{re.escape(anchor)}[\"']", text, re.IGNORECASE):
        return True
    for heading in re.findall(r"^#{1,6}\s+(.+?)\s*#*\s*$", text, re.MULTILINE):
        heading = re.sub(r"\{#([^}]+)\}\s*$", "", heading).strip()
        slug = re.sub(r"[^\w\s-]", "", heading.lower()).strip().replace(" ", "-")
        if slug == anchor:
            return True
    return False


def _version_core(candidate_version):
    """Numeric core of a semver candidate version, e.g. 0.2.0-rc.1 -> 0.2.0."""
    return candidate_version.split("-", 1)[0].split("+", 1)[0]


def _version_anchor_label(candidate_version):
    """Short anchor label that names the approved release, e.g. 0.2.0 -> v020-."""
    return VERSION_LABEL_PREFIX + _version_core(candidate_version).replace(".", "") + "-"


def _review_binding_error(report_value, candidate_version):
    """Bind a production review report path and its anchor to the approved version.

    Without this binding a manifest could bump candidate_version and keep pointing at
    approvals that were written for an older release.
    """
    path_value, _, anchor = report_value.partition("#")
    token = re.compile(rf"(?<![0-9A-Za-z.])v{re.escape(candidate_version)}(?![0-9A-Za-z.])")
    if not token.search(path_value):
        return (f"review report path must name the approved version "
                f"v{candidate_version}: {path_value}")
    label = _version_anchor_label(candidate_version)
    if not anchor:
        return (f"review report must carry a {label} anchor for v{candidate_version}: "
                f"{path_value}")
    if not anchor.startswith(label):
        return (f"review report anchor must start with {label} for v{candidate_version}: "
                f"{anchor}")
    return None


def _review_candidate_error(candidate):
    """Bind a production review manifest to the exact committed diff under review."""
    result = {"commit": candidate.get("commit"), "diff_sha256": candidate.get("diff_sha256"),
              "head": None, "dirty": None, "actual_diff_sha256": None}
    if not re.fullmatch(r"[0-9a-f]{40}", result["commit"] or ""):
        return "review candidate.commit must be a full 40-character Git SHA", result
    if not re.fullmatch(r"[0-9a-f]{64}", result["diff_sha256"] or ""):
        return "review candidate.diff_sha256 must be a SHA-256 hex digest", result
    try:
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True,
                              timeout=10, check=False)
        status = subprocess.run(["git", "status", "--porcelain", "--untracked-files=all"],
                                cwd=ROOT, capture_output=True, timeout=10, check=False)
        diff_command = ["git", "show", "--no-ext-diff", "--no-textconv", "--format=",
                        "--binary", result["commit"], "--", ".",
                        *(f":(exclude){path}" for path in CANDIDATE_DIFF_EXCLUDES)]
        diff = subprocess.run(diff_command, cwd=ROOT,
                              capture_output=True, timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"review candidate Git validation is unavailable: {error}", result
    if head.returncode != 0:
        return "review candidate HEAD is unavailable: " + head.stderr.decode("utf-8", "replace").strip(), result
    if status.returncode != 0:
        return "review candidate worktree status is unavailable: " + status.stderr.decode("utf-8", "replace").strip(), result
    if diff.returncode != 0:
        return "review candidate commit diff is unavailable: " + diff.stderr.decode("utf-8", "replace").strip(), result
    result["head"] = head.stdout.decode("ascii", "replace").strip()
    result["dirty"] = bool(status.stdout.strip())
    result["actual_diff_sha256"] = hashlib.sha256(diff.stdout).hexdigest()
    if result["head"] != result["commit"]:
        return "review candidate commit is stale: HEAD does not match candidate.commit", result
    if result["dirty"]:
        return "review candidate requires a clean worktree", result
    if result["actual_diff_sha256"] != result["diff_sha256"]:
        return "review candidate diff SHA-256 does not match candidate.diff_sha256", result
    return None, result


def _candidate_version_error(candidate_version, release_version):
    """Reject approvals that were granted for a different release version."""
    if not isinstance(release_version, str) or not CANDIDATE_VERSION_PATTERN.fullmatch(release_version):
        return f"release {PRODUCTION_VERSION_FILE} is not a valid semver version: {release_version!r}"
    if candidate_version is None:
        return "production review manifest requires candidate_version"
    if not isinstance(candidate_version, str) or not CANDIDATE_VERSION_PATTERN.fullmatch(candidate_version):
        return "production review manifest candidate_version must be a semver string"
    if candidate_version != release_version:
        return ("production review manifest candidate_version is stale: reviews approve "
                f"{candidate_version} but {PRODUCTION_VERSION_FILE} is {release_version}")
    return None


def evaluate_reviews(document):
    policy = document.get("review_policy")
    required = policy.get("required_models", []) if policy else []
    summary = {"status": "blocked", "manifest": policy.get("manifest") if policy else None,
               "required_models": required, "reviews": [], "candidate": None,
               "candidate_version": None, "release_version": None,
               "candidate_validation": None, "reason": None,
               "version_anchor_label": None}
    if not policy:
        summary["reason"] = "review_policy is missing"
        return summary
    manifest = Path(policy["manifest"])
    if not manifest.is_absolute():
        manifest = ROOT / manifest
    summary["manifest"] = str(manifest)
    try:
        review_document = json.loads(manifest.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        summary["reason"] = f"review manifest is unavailable or invalid: {error}"
        return summary
    if not isinstance(review_document, dict) or review_document.get("schema_version") != 1 or not isinstance(review_document.get("reviews"), list):
        summary["reason"] = "review manifest schema_version/reviews is invalid"
        return summary
    production_manifest = manifest.resolve() == (ROOT / PRODUCTION_REVIEW_MANIFEST).resolve()
    if production_manifest:
        version_path = ROOT / PRODUCTION_VERSION_FILE
        try:
            release_version = version_path.read_text(encoding="utf-8").strip()
        except OSError as error:
            summary["reason"] = f"release {PRODUCTION_VERSION_FILE} is unavailable: {error}"
            return summary
        summary["candidate_version"] = review_document.get("candidate_version")
        summary["release_version"] = release_version
        version_error = _candidate_version_error(summary["candidate_version"], release_version)
        if version_error:
            summary["reason"] = version_error
            return summary
        receipt_value = review_document.get("candidate_receipt")
        summary["candidate_receipt"] = receipt_value
        if receipt_value != PRODUCTION_CANDIDATE_RECEIPT:
            summary["reason"] = f"production review manifest requires candidate_receipt={PRODUCTION_CANDIDATE_RECEIPT}"
            return summary
        receipt_path = ROOT / receipt_value
        try:
            receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            summary["reason"] = f"review candidate receipt is unavailable or invalid: {error}"
            return summary
        if (not isinstance(receipt, dict) or receipt.get("schema_version") != 1
                or not isinstance(receipt.get("created_at"), str) or not receipt["created_at"]):
            summary["reason"] = "review candidate receipt schema_version/created_at is invalid"
            return summary
        candidate = {"commit": receipt.get("commit"), "diff_sha256": receipt.get("diff_sha256")}
        summary["candidate"] = candidate
        error, validation = _review_candidate_error(candidate)
        summary["candidate_validation"] = validation
        if error:
            summary["reason"] = error
            return summary
        summary["version_anchor_label"] = _version_anchor_label(summary["candidate_version"])
    reviews = review_document["reviews"]
    summary["reviews"] = reviews
    seen = set()
    for review in reviews:
        if not isinstance(review, dict):
            summary["reason"] = "review manifest contains a non-object entry"
            return summary
        model = review.get("model")
        if not isinstance(model, str) or not model:
            summary["reason"] = "review manifest contains an invalid model"
            return summary
        if model in seen:
            summary["reason"] = f"duplicate review model: {model}"
            return summary
        seen.add(model)
        if review.get("status") not in ("approved", "rejected", "blocked"):
            summary["reason"] = f"invalid review status: {model}"
            return summary
        if not isinstance(review.get("reviewer"), str) or review["reviewer"].strip().lower() in {
                "", "pending", "todo", "tbd", "n/a", "none", "-"}:
            summary["reason"] = f"invalid or placeholder reviewer: {model}"
            return summary
        blockers = review.get("blockers")
        if isinstance(blockers, bool) or not isinstance(blockers, int) or blockers < 0:
            summary["reason"] = f"invalid blocker count: {model}"
            return summary
        report_value = review.get("report")
        if not isinstance(report_value, str) or not report_value:
            summary["reason"] = f"invalid report path: {model}"
            return summary
        if production_manifest:
            binding_error = _review_binding_error(report_value, summary["candidate_version"])
            if binding_error:
                summary["reason"] = f"{binding_error} ({model})"
                return summary
        report = Path(report_value.split("#", 1)[0])
        if not report.is_absolute():
            report = ROOT / report
        try:
            report.resolve().relative_to(ROOT)
        except ValueError:
            summary["reason"] = f"report path escapes repository: {model}"
            return summary
        if not report.is_file():
            summary["reason"] = f"required review report is missing: {model}"
            return summary
        report_text = report.read_text(encoding="utf-8")
        anchor = report_value.split("#", 1)[1] if "#" in report_value else None
        if anchor and not _anchor_exists(report_text, anchor):
            summary["reason"] = f"review report anchor is missing: {model}"
            return summary
    for model in required:
        matches = [review for review in reviews if isinstance(review, dict) and review.get("model") == model]
        if not matches:
            summary["reason"] = f"required review model is missing: {model}"
            return summary
        review = matches[-1]
        if policy.get("require_approved", True) and review.get("status") != "approved":
            summary["reason"] = f"required review is not approved: {model}"
            return summary
        if review.get("blockers") != 0:
            summary["reason"] = f"required review has blockers: {model}"
            return summary
        report = Path(str(review.get("report", "")).split("#", 1)[0])
        if not report.is_absolute():
            report = ROOT / report
        if not report.is_file():
            summary["reason"] = f"required review report is missing: {model}"
            return summary
    summary["status"] = "passed"
    return summary


def _git_environment():
    executable = shutil.which("git")
    result = {"git_head": None, "git_head_status": "unavailable", "git_dirty": None,
              "git_status_porcelain": None, "git_status_status": "unavailable"}
    if executable is None:
        result["git_reason"] = "git executable is unavailable"
        return result
    try:
        head = subprocess.run([executable, "rev-parse", "HEAD"], cwd=ROOT,
                              text=True, capture_output=True, timeout=10, check=False)
        status = subprocess.run([executable, "status", "--porcelain"], cwd=ROOT,
                                text=True, capture_output=True, timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        result["git_reason"] = str(error)
        return result
    if head.returncode == 0:
        result.update(git_head=head.stdout.strip(), git_head_status="available")
    else:
        result["git_reason"] = head.stderr.strip()
    if status.returncode == 0:
        result.update(git_status_porcelain=status.stdout, git_status_status="available",
                      git_dirty=bool(status.stdout.strip()))
    return result


def _policy_summary(document):
    policy = {"makefile_policy": document["makefile_policy"],
              "evidence_policy": document["evidence_policy"]}
    encoded = json.dumps(policy, sort_keys=True, ensure_ascii=False).encode("utf-8")
    return {**policy, "sha256": hashlib.sha256(encoded).hexdigest()}


def write_evidence(path, evidence):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(evidence, stream, indent=2, ensure_ascii=False)
        stream.write("\n")
    os.replace(temporary, path)


def _evidence_freshness_error(evidence, config):
    """Reject evidence that is not bound to the current config and clean Git state."""
    environment = evidence.get("environment") if isinstance(evidence, dict) else None
    if not isinstance(environment, dict):
        return "evidence environment is missing or invalid"
    try:
        config_sha256 = hashlib.sha256(config.read_bytes()).hexdigest()
    except OSError as error:
        return f"report config is unavailable: {error}"
    if environment.get("config_sha256") != config_sha256:
        return ("evidence environment.config_sha256 is stale: "
                f"expected {config_sha256}, got {environment.get('config_sha256')!r}")
    git = _git_environment()
    if git["git_head_status"] != "available":
        return f"evidence environment.git_head cannot be validated: {git.get('git_reason', 'HEAD is unavailable')}"
    if environment.get("git_head") != git["git_head"]:
        return ("evidence environment.git_head is stale: "
                f"expected {git['git_head']}, got {environment.get('git_head')!r}")
    if environment.get("git_dirty") is not False:
        return "evidence environment.git_dirty must be false"
    return None


def _add_common(parser):
    parser.add_argument("--config", type=Path, default=ROOT / "config" / "verification.json")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    plan = commands.add_parser("plan", help="validate and print the ordered verification plan")
    _add_common(plan)
    run = commands.add_parser("run", help="execute required checks and write JSON evidence")
    _add_common(run)
    run.add_argument("--evidence-dir", type=Path)
    report = commands.add_parser("report", help="read the latest JSON evidence")
    _add_common(report)
    report.add_argument("--evidence-dir", type=Path, default=ROOT / "artifacts" / "verification")
    args = parser.parse_args(argv)
    try:
        if args.command == "report":
            path = args.evidence_dir / "evidence.json"
            evidence = json.loads(path.read_text(encoding="utf-8"))
            freshness_error = _evidence_freshness_error(evidence, args.config)
            if freshness_error:
                raise ContractError(freshness_error)
            print(json.dumps(evidence, indent=2, ensure_ascii=False))
            return 0 if evidence.get("status") == "passed" else 1
        review_override = os.environ.get("LOIMI_TEST_REVIEW_MANIFEST")
        document = load_contract(args.config, allow_manifest_override=review_override is not None)
        if review_override is not None:
            document["review_policy"]["manifest"] = review_override
        if args.command == "plan":
            print(json.dumps(build_plan(document), indent=2, ensure_ascii=False))
            return 0
        clock = time.monotonic()
        checks = run_checks(document)
        review = evaluate_reviews(document)
        counterexamples = []
        for check in checks:
            if check["kind"] == "formal":
                formal_result = _last_json_result(check.get("stdout"))
                if formal_result and isinstance(formal_result.get("counterexamples"), list):
                    counterexamples.extend(formal_result["counterexamples"])
        check_status = aggregate_checks(
            checks, allow_skip=document["evidence_policy"].get("allow_skip", False))
        status = "blocked" if check_status == "passed" and review["status"] == "blocked" else check_status
        if review_override is not None and status == "passed":
            status = "blocked"
        if status != "passed" and not counterexamples:
            counterexamples.append({"invariant": "verification_not_passed", "status": status,
                                    "failed_checks": [item["kind"] for item in checks if item["status"] != "passed"],
                                    "review_status": review["status"], "review_reason": review["reason"]})
        evidence = {
            "schema_version": SCHEMA_VERSION,
            "started_at": checks[0]["started_at"] if checks else None,
            "finished_at": datetime.now(timezone.utc).isoformat(),
            "duration_seconds": round(time.monotonic() - clock, 6),
            "status": status,
            "review": review,
            "environment": {
                "python": sys.version.split()[0], "platform": platform.platform(),
                "cwd": str(ROOT), "config": str(args.config),
                "config_sha256": hashlib.sha256(args.config.read_bytes()).hexdigest(),
                "overrides": {
                    "config": str(args.config), "evidence_dir": str(args.evidence_dir),
                    "run_id": os.environ.get("VERIFY_RUN_ID"),
                    "review_manifest_override": review_override,
                    "vm": {key: value for key, value in os.environ.items() if key.startswith("VERIFY_VM_")},
                },
                **_git_environment(),
            },
            "policy": _policy_summary(document),
            "models": document["models"],
            "required_review_models": document["required_review_models"],
            "checks": checks,
            "counterexamples": counterexamples,
        }
        directory = args.evidence_dir or (ROOT / document["evidence_policy"]["directory"])
        write_evidence(directory / "evidence.json", evidence)
        print(json.dumps(evidence, indent=2, ensure_ascii=False))
        return 0 if status == "passed" else 1
    except (ContractError, OSError, json.JSONDecodeError) as error:
        print(f"verify: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
