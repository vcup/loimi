#!/usr/bin/env python3
"""Remove an evidence directory only when strictly contained in the repository."""

import argparse
import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--path", type=Path, required=True)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    target = args.path.resolve()
    try:
        target.relative_to(root)
    except ValueError:
        print(json.dumps({"status": "failed", "reason": "clean path is outside repository"}), file=sys.stderr)
        return 2
    if target == root:
        print(json.dumps({"status": "failed", "reason": "clean path is repository root"}), file=sys.stderr)
        return 2
    existed = target.exists()
    if existed:
        if not target.is_dir():
            print(json.dumps({"status": "failed", "reason": "clean path is not a directory"}), file=sys.stderr)
            return 2
        shutil.rmtree(target)
    print(json.dumps({"status": "passed", "path": str(target), "existed": existed}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
