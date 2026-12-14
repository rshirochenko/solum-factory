#!/usr/bin/env bash
# Wait until required main-branch gates are green for the deploy SHA.
# Bash + gh + jq only (no Node / no Python).
#
# Required checks (must match job `name:` fields):
#   - Rust + factory validate
#   - TLA+ model check / Lean 4 proofs / Kani proofs
#   - Proof report
#   - cargo-deny / cargo-audit
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

WAIT_TIMEOUT_SECS="${DEPLOY_GATES_TIMEOUT_SECS:-10800}"
WAIT_POLL_SECS="${DEPLOY_GATES_POLL_SECS:-30}"

REQUIRED_CHECKS=(
  "Rust + factory validate"
  "TLA+ model check"
  "Lean 4 proofs"
  "Kani proofs"
  "Proof report"
  "cargo-deny"
  "cargo-audit"
)

log() { printf 'deploy-gates: %s\n' "$*"; }
die() { printf 'deploy-gates: error: %s\n' "$*" >&2; exit 1; }

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

resolve_sha() {
  if [[ -n "${DEPLOY_GATES_COMMIT:-}" ]]; then
    printf '%s' "$DEPLOY_GATES_COMMIT"
  elif [[ -n "${GITHUB_SHA:-}" ]]; then
    printf '%s' "$GITHUB_SHA"
  else
    git rev-parse HEAD
  fi
}

check_conclusion() {
  # Prints: pending|pass|fail|skipped|missing
  local name="$1"
  local sha="$2"
  local row=""
  local repo="${GITHUB_REPOSITORY:-}"
  if [[ -z "$repo" ]]; then
    repo="$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)"
  fi
  [[ -n "$repo" ]] || die "cannot resolve GITHUB_REPOSITORY"

  row="$(gh api "repos/${repo}/commits/${sha}/check-runs" --paginate 2>/dev/null \
    | jq -c --arg n "$name" '
        [.check_runs[]? | select(.name == $n)]
        | sort_by(.started_at) | reverse | .[0]
        | if . == null then empty
          else {
            name: .name,
            state: .status,
            bucket: (
              if .conclusion == "success" then "pass"
              elif .conclusion == "skipped" then "skipping"
              elif .conclusion == null or .conclusion == "" then "pending"
              elif .conclusion == "cancelled" then "cancel"
              else "fail" end
            )
          }
          end' || true)"

  if [[ -z "$row" || "$row" == "null" ]]; then
    printf 'missing'
    return
  fi
  local state bucket
  state="$(jq -r '.state // empty' <<<"$row")"
  bucket="$(jq -r '.bucket // empty' <<<"$row")"
  case "$bucket" in
    pass) printf 'pass' ;;
    fail|cancel) printf 'fail' ;;
    skipping|skip*) printf 'skipped' ;;
    pending|*)
      case "$state" in
        SUCCESS|success) printf 'pass' ;;
        FAILURE|failure|ERROR|error|CANCELLED|cancelled|TIMED_OUT|timed_out) printf 'fail' ;;
        SKIPPED|skipped|NEUTRAL|neutral) printf 'skipped' ;;
        *) printf 'pending' ;;
      esac
      ;;
  esac
}

main() {
  require_cmd gh
  require_cmd jq
  local sha
  sha="$(resolve_sha)"
  log "waiting for required gates on ${sha}"

  local start now elapsed
  start="$(date +%s)"
  while true; do
    now="$(date +%s)"
    elapsed=$((now - start))
    if [[ "$elapsed" -ge "$WAIT_TIMEOUT_SECS" ]]; then
      die "timed out after ${WAIT_TIMEOUT_SECS}s waiting for required gates"
    fi

    local all_done=1
    local any_fail=0
    local c status
    for c in "${REQUIRED_CHECKS[@]}"; do
      status="$(check_conclusion "$c" "$sha")"
      log "  [$status] $c"
      case "$status" in
        pending|missing) all_done=0 ;;
        fail) any_fail=1 ;;
        pass|skipped) ;;
        *) all_done=0 ;;
      esac
    done

    if [[ "$all_done" -eq 1 ]]; then
      if [[ "$any_fail" -eq 1 ]]; then
        die "required gate(s) failed for ${sha}; refusing deploy"
      fi
      log "all required gates green for ${sha}"
      return 0
    fi

    sleep "$WAIT_POLL_SECS"
  done
}

main "$@"
