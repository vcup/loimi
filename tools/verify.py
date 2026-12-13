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
KINDS = ("static", "integration", "build", "vm")
SCHEMA_VERSION = 1
PRODUCTION_REVIEW_MANIFEST = "config/review-manifest.json"
PRODUCTION_CANDIDATE_RECEIPT = "artifacts/review/candidate.json"
PRODUCTION_VERSION_FILE = "VERSION"
CANDIDATE_VERSION_PATTERN = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:[-+][0-9A-Za-z.-]+)?$")
CANDIDATE_DIFF_EXCLUDES = ()  # Shared with the receipt writer; include every committed path.
REVIEW_PERSPECTIVES = ("integration-evidence", "webui-accessibility", "runtime-api-tests")
REVIEW_SIGNATURE_NAMESPACE = "loimi-release-review"
REVIEW_TRUST_CONFIG = "loimi.reviewAllowedSignersFile"
GIT_SHA = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")
REVIEW_PRINCIPAL = re.compile(r"[a-z0-9][a-z0-9._+%-]*@[a-z0-9][a-z0-9.-]*")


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


def validate_contract(document, allow_manifest_override=False):
    if not isinstance(document, dict):
        raise ContractError("verification config must be an object")
    if document.get("schema_version") != SCHEMA_VERSION:
        raise ContractError(f"schema_version must be {SCHEMA_VERSION}")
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
    if review.get("require_approved") is not True:
        raise ContractError("review_policy.require_approved must be true")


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
        names = [("LOIMI_STAGE_STATIC_EXIT", 1), ("LOIMI_STAGE_INTEGRATION_EXIT", 2), ("LOIMI_STAGE_BUILD_EXIT", 4)]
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


def _review_file(base, name):
    if not isinstance(name, str) or not name or Path(name).is_absolute() or ".." in Path(name).parts:
        raise ContractError(f"invalid review evidence path: {name!r}")
    path = (base / name).resolve()
    if not path.is_relative_to(base) or not path.is_file():
        raise ContractError(f"review evidence is missing or escapes {base}: {name}")
    return path


def _unique_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ContractError(f"duplicate review JSON field: {key}")
        fields[key] = value
    return fields


def _review_json(raw, version):
    value = json.loads(raw, object_pairs_hook=_unique_fields)
    if not isinstance(value, dict) or type(value.get("schema_version")) is not int or value["schema_version"] != version:
        raise ContractError(f"review schema_version must be {version}")
    return value


def _review_git(*args):
    result = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, timeout=30, check=False)
    if result.returncode != 0:
        raise ContractError(f"review Git {args[0]} failed: {result.stderr.decode(errors='replace').strip()}")
    return result.stdout


def _candidate_binding(summary, receipt):
    version = summary["release_version"]
    if not CANDIDATE_VERSION_PATTERN.fullmatch(version):
        raise ContractError(f"release {PRODUCTION_VERSION_FILE} is not a valid semver version: {version!r}")
    commit, digest = receipt.get("commit"), receipt.get("diff_sha256")
    if not isinstance(commit, str) or not GIT_SHA.fullmatch(commit):
        raise ContractError("review candidate.commit must be a full Git SHA")
    if not isinstance(digest, str) or not SHA256.fullmatch(digest):
        raise ContractError("review candidate.diff_sha256 must be a SHA-256 hex digest")
    created = receipt.get("created_at")
    if not isinstance(created, str) or datetime.fromisoformat(created).utcoffset() is None:
        raise ContractError("review candidate receipt created_at must include a time zone")
    binding = {"version": version, "commit": commit, "diff_sha256": digest}
    summary["candidate"] = binding
    head = _review_git("rev-parse", "HEAD").decode("ascii").strip()
    if commit != head:
        raise ContractError("review candidate commit is stale: HEAD does not match candidate.commit")
    if _review_git("status", "--porcelain", "--untracked-files=all").strip():
        raise ContractError("review candidate requires a clean worktree")
    diff = _review_git("show", "--no-ext-diff", "--no-textconv", "--format=", "--binary", head, "--", ".")
    if hashlib.sha256(diff).hexdigest() != digest:
        raise ContractError("review candidate diff SHA-256 does not match candidate.diff_sha256")
    return binding


def _review_trust():
    configured = subprocess.run(["git", "config", "--local", "--get", REVIEW_TRUST_CONFIG],
                                cwd=ROOT, capture_output=True, timeout=10, check=False)
    if configured.returncode == 1 and not configured.stderr:
        return None
    if configured.returncode != 0:
        raise ContractError(f"cannot read {REVIEW_TRUST_CONFIG}")
    value = configured.stdout.decode().strip()
    path = Path(value)
    if not path.is_absolute():
        raise ContractError(f"{REVIEW_TRUST_CONFIG} must be an absolute path outside the checkout")
    path = path.resolve()
    if path.is_relative_to(ROOT.resolve()) or not path.is_file():
        raise ContractError(f"{REVIEW_TRUST_CONFIG} must name an existing file outside the checkout")
    return path


def _candidate_contributors(commit):
    # Conservatively exclude contributors in the reachable history; a mutable tag
    # must not let candidate authors declare themselves independent.
    if _review_git("rev-parse", "--is-shallow-repository").strip() != b"false":
        raise ContractError("review independence requires complete Git history")
    identities = _review_git("--no-replace-objects", "log", "--format=%ae%n%aE%n%ce%n%cE%n%(trailers:key=Co-authored-by,valueonly)", commit)
    text = identities.decode("utf-8", errors="replace").lower()
    return set(text.splitlines()) | set(re.findall(r"<([^<>\r\n]+)>", text))


def _review_signature(raw, signature, reviewer, trust):
    verified = subprocess.run(
        ["ssh-keygen", "-Y", "verify", "-f", str(trust), "-I", reviewer,
         "-n", REVIEW_SIGNATURE_NAMESPACE, "-s", str(signature)],
        input=raw, capture_output=True, timeout=10, check=False, env={**os.environ, "LC_ALL": "C"},
    )
    key = re.search(rb"\bkey (SHA256:[A-Za-z0-9+/]+)\s*$", verified.stdout)
    if verified.returncode != 0 or not key:
        raise ContractError(f"untrusted or invalid review signature: {reviewer}")
    return key[1].decode("ascii")


def _verify_attestation(base, perspective, binding, trust, contributors):
    name = f"{perspective}.json"
    raw = _review_file(base, name).read_bytes()
    review = _review_json(raw, 1)
    identity = review.get("reviewer")
    if not isinstance(identity, str) or not REVIEW_PRINCIPAL.fullmatch(identity):
        raise ContractError(f"invalid reviewer principal: {perspective}")
    if identity in contributors:
        raise ContractError(f"candidate contributor cannot approve their own work: {identity}")
    key = _review_signature(raw, _review_file(base, name + ".sig"), identity, trust) if trust else None
    if review.get("perspective") != perspective or review.get("candidate") != binding:
        raise ContractError(f"stale or wrong-perspective review attestation: {perspective}")
    blockers = review.get("blockers")
    if review.get("status") != "approved" or type(blockers) is not int or blockers != 0:
        raise ContractError(f"review is not approved with zero blockers: {perspective}")
    evidence = review.get("evidence")
    if not isinstance(evidence, list) or not evidence:
        raise ContractError(f"review must reference evidence: {perspective}")
    paths = set()
    raw_digests = set()
    for item in evidence:
        if not isinstance(item, dict) or not isinstance(item.get("sha256"), str) or not SHA256.fullmatch(item["sha256"]):
            raise ContractError(f"invalid review evidence digest: {perspective}")
        path = _review_file(base, item.get("path"))
        if not path.is_relative_to(base / "evidence") or path in paths or path.stat().st_size == 0:
            raise ContractError(f"review evidence must be distinct, nonempty files under evidence/: {perspective}")
        with path.open("rb") as data:
            if hashlib.file_digest(data, "sha256").hexdigest() != item["sha256"]:
                raise ContractError(f"review evidence SHA-256 does not match: {item['path']}")
        paths.add(path)
        raw_digests.add(item["sha256"])
    return {**review, "signing_key": key, "attestation_sha256": hashlib.sha256(raw).hexdigest()}, raw_digests


def evaluate_reviews(document):
    policy = document.get("review_policy", {})
    summary = {"status": "blocked", "manifest": policy.get("manifest"),
               "required_perspectives": list(REVIEW_PERSPECTIVES), "reviews": [],
               "candidate": None, "release_version": None, "reason": None}
    try:
        if policy.get("manifest") != PRODUCTION_REVIEW_MANIFEST or policy.get("require_approved") is not True:
            raise ContractError("non-production review manifest or review policy cannot approve a candidate")
        root = ROOT.resolve()
        manifest = _review_json(_review_file(root, PRODUCTION_REVIEW_MANIFEST).read_bytes(), 2)
        if manifest.get("candidate_receipt") != PRODUCTION_CANDIDATE_RECEIPT:
            raise ContractError(f"review manifest requires candidate_receipt={PRODUCTION_CANDIDATE_RECEIPT}")
        if manifest.get("required_perspectives") != list(REVIEW_PERSPECTIVES):
            raise ContractError("review manifest must declare all three required perspectives")
        summary["release_version"] = (root / PRODUCTION_VERSION_FILE).read_text(encoding="utf-8").strip()
        receipt_path = _review_file(root, PRODUCTION_CANDIDATE_RECEIPT)
        base = root / Path(PRODUCTION_CANDIDATE_RECEIPT).parent
        if receipt_path != base / "candidate.json":
            raise ContractError("candidate receipt must not be redirected")
        binding = _candidate_binding(summary, _review_json(receipt_path.read_bytes(), 1))
        trust = _review_trust()
        contributors = _candidate_contributors(binding["commit"])
        identities, keys, evidence_sets = set(), set(), set()
        for perspective in REVIEW_PERSPECTIVES:
            review, digests = _verify_attestation(base, perspective, binding, trust, contributors)
            identity, key = review["reviewer"], review["signing_key"]
            if identity in identities or (key is not None and key in keys):
                raise ContractError(f"duplicate reviewer or signing key: {identity}")
            if frozenset(digests) in evidence_sets:
                raise ContractError(f"review perspectives cannot reuse an identical evidence set: {perspective}")
            identities.add(identity)
            if key is not None:
                keys.add(key)
            evidence_sets.add(frozenset(digests))
            summary["reviews"].append(review)
        summary["status"] = "passed"
    except (ValueError, OSError, subprocess.TimeoutExpired, RuntimeError) as error:
        summary["reason"] = str(error)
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


def _production_config():
    return ROOT / "config" / "verification.json"


def _passing_report_error(evidence, config):
    if config.resolve() != _production_config().resolve() or os.environ.get("LOIMI_TEST_REVIEW_MANIFEST") is not None:
        return "passing evidence requires the production verification config and review policy"
    document = load_contract(config)
    review = evaluate_reviews(document)
    if review["status"] != "passed" or evidence.get("review") != review:
        return "passing evidence does not match the current independent reviews"
    checks = evidence.get("checks")
    plan = build_plan(document)["checks"]
    if (evidence.get("schema_version") != SCHEMA_VERSION or evidence.get("counterexamples") != []
            or evidence.get("policy") != _policy_summary(document)
            or not isinstance(checks, list) or len(checks) != len(plan)):
        return "passing evidence has an incomplete verification record"
    for recorded, expected in zip(checks, plan):
        if (not isinstance(recorded, dict) or recorded.get("kind") != expected["kind"]
                or recorded.get("command") != expected["command"] or recorded.get("required") is not True
                or recorded.get("status") != "passed" or type(recorded.get("exit_code")) is not int
                or recorded["exit_code"] != 0):
            return f"passing evidence has an invalid {expected['kind']} check"
        if expected["kind"] == "vm":
            summaries = [item for item in _json_results(recorded.get("stdout"))
                         if "stages" in item and "boot_mode" in item]
            if not summaries or _vm_error(summaries[-1]):
                return "passing evidence has no valid VM lifecycle record"
    return None


def _add_common(parser):
    parser.add_argument("--config", type=Path, default=_production_config())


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
            if evidence.get("status") == "passed":
                error = _passing_report_error(evidence, args.config)
                if error:
                    raise ContractError(error)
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
        if review["status"] == "passed" and review_override is not None:
            review.update(status="blocked", reason="test review override cannot approve a candidate")
        if review["status"] == "passed" and args.config.resolve() != _production_config().resolve():
            review.update(status="blocked", reason="non-production verification config cannot approve a candidate")
        counterexamples = []
        check_status = aggregate_checks(
            checks, allow_skip=document["evidence_policy"].get("allow_skip", False))
        status = "blocked" if check_status == "passed" and review["status"] == "blocked" else check_status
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
