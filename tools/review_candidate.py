#!/usr/bin/env python3
"""Generate the gitignored receipt binding reviews to the current clean commit."""

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from verify import CANDIDATE_DIFF_EXCLUDES, PRODUCTION_CANDIDATE_RECEIPT

ROOT = Path(__file__).resolve().parents[1]


class CandidateError(ValueError):
    """The current checkout cannot produce a signable candidate receipt."""


def _git(root, arguments):
    try:
        return subprocess.run(["git", *arguments], cwd=root, capture_output=True,
                              timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise CandidateError(f"Git candidate validation is unavailable: {error}") from error


def _successful(result, description):
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", "replace").strip()
        raise CandidateError(f"{description} failed: {detail}")
    return result.stdout


def build_receipt(root=ROOT):
    """Require a clean HEAD and hash the candidate's review-relevant commit diff."""
    head = _successful(_git(root, ["rev-parse", "HEAD"]), "Git HEAD").decode("ascii", "replace").strip()
    status = _git(root, ["status", "--porcelain", "--untracked-files=all"])
    _successful(status, "Git worktree status")
    if status.stdout.strip():
        raise CandidateError("candidate receipt requires a clean worktree")
    if _git(root, ["check-ignore", "-q", PRODUCTION_CANDIDATE_RECEIPT]).returncode != 0:
        raise CandidateError(f"candidate receipt path must be gitignored: {PRODUCTION_CANDIDATE_RECEIPT}")
    arguments = ["show", "--no-ext-diff", "--no-textconv", "--format=", "--binary", head,
                 "--", ".", *(f":(exclude){path}" for path in CANDIDATE_DIFF_EXCLUDES)]
    diff = _successful(_git(root, arguments), "candidate diff")
    return {
        "schema_version": 1,
        "commit": head,
        "diff_sha256": hashlib.sha256(diff).hexdigest(),
        "created_at": datetime.now(timezone.utc).isoformat(),
    }


def write_receipt(root=ROOT):
    receipt = build_receipt(root)
    path = root / PRODUCTION_CANDIDATE_RECEIPT
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(receipt, stream, indent=2, ensure_ascii=False)
        stream.write("\n")
    os.replace(temporary, path)
    return receipt


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    try:
        receipt = write_receipt(args.root.resolve())
    except (CandidateError, OSError) as error:
        print(f"review-candidate: {error}", file=sys.stderr)
        return 1
    print(json.dumps(receipt, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
