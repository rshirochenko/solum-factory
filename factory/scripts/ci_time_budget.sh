#!/usr/bin/env bash
# Fail when a CI job exceeds its documented time budget.
# Usage: ci_time_budget.sh <job-name> <elapsed-seconds>
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUDGET_FILE="${CI_TIME_BUDGET_FILE:-${FACTORY_ROOT}/docs/ci-time-budget.json}"

JOB_NAME="${1:-}"
ELAPSED_SECS="${2:-}"

if [[ -z "$JOB_NAME" || -z "$ELAPSED_SECS" ]]; then
  echo "usage: $0 <job-name> <elapsed-seconds>" >&2
  exit 2
fi

if [[ ! -f "$BUDGET_FILE" ]]; then
  echo "error: budget file missing: $BUDGET_FILE" >&2
  exit 1
fi

if ! [[ "$ELAPSED_SECS" =~ ^[0-9]+$ ]]; then
  echo "error: elapsed-seconds must be an integer, got: $ELAPSED_SECS" >&2
  exit 2
fi

# Prefer jq; fall back to python3 stdlib json (always present in CI).
read_budget() {
  local job="$1"
  if command -v jq >/dev/null 2>&1; then
    jq -r --arg job "$job" '
      .jobs[$job].maxMinutes // empty
    ' "$BUDGET_FILE"
  else
    python3 - "$BUDGET_FILE" "$job" <<'PY'
import json, sys
path, job = sys.argv[1], sys.argv[2]
data = json.load(open(path, encoding="utf-8"))
entry = (data.get("jobs") or {}).get(job) or {}
val = entry.get("maxMinutes")
print(val if val is not None else "")
PY
  fi
}

MAX_MINUTES="$(read_budget "$JOB_NAME")"
if [[ -z "$MAX_MINUTES" || "$MAX_MINUTES" == "null" ]]; then
  echo "error: no budget entry for job ${JOB_NAME@Q} in $BUDGET_FILE" >&2
  echo "Add the job under \"jobs\" or pass the exact CI job name." >&2
  exit 1
fi

MAX_SECS=$((MAX_MINUTES * 60))
ELAPSED_MIN="$(python3 -c "print(round(${ELAPSED_SECS}/60, 2))")"

echo "ci_time_budget: job=${JOB_NAME} elapsed=${ELAPSED_SECS}s (${ELAPSED_MIN}m) budget=${MAX_MINUTES}m"

if (( ELAPSED_SECS > MAX_SECS )); then
  echo "error: CI time budget exceeded for ${JOB_NAME}" >&2
  echo "  elapsed ${ELAPSED_SECS}s > budget ${MAX_SECS}s (${MAX_MINUTES}m)" >&2
  echo "Speed up the job (cache, shard, lock) — do not cut verification coverage." >&2
  exit 1
fi

echo "ci_time_budget: ok"
