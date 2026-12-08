#!/usr/bin/env bash
# Thin wrapper: orchestration and failure policy live in Makefile/tools.
set -euo pipefail
if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
  exec make help
fi
exec make verify-all "$@"
