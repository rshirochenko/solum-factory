#!/usr/bin/env bash
# Aggregate verification proof fragments into a reproducible PR report.
#
# Subcommands:
#   wait       — poll until source verification checks finish for HEAD/PR SHA
#   collect    — download proof-fragment-* artifacts from sibling workflow runs
#   generate   — build REPORT.md + report.json from local fragments
#   comment    — sticky-update a PR comment (bash + gh only)
#   gate       — exit 1 if aggregate status is fail
#   skip-fragment <gate> … — write a skipped fragment (CI path filters)
#   local      — generate a report from whatever fragments exist (dev)
#
# Hard constraints: bash + jq + gh + coreutils. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

STICKY_MARKER="${PROOF_STICKY_MARKER:-<!-- solum-proof-report -->}"

FRAGMENTS_DIR="${PROOF_FRAGMENT_DIR:-$ROOT/proof-fragments}"
REPORT_DIR="${PROOF_REPORT_DIR:-$ROOT/proof-report}"
WAIT_TIMEOUT_SECS="${PROOF_WAIT_TIMEOUT_SECS:-10800}"
WAIT_POLL_SECS="${PROOF_WAIT_POLL_SECS:-30}"

# Source checks the aggregator waits on (must match job `name:` in workflows).
# Mutants/fuzz workflows are pull_request-oriented; on push they are optional.
CI_CHECKS=(
  "TLA+ model check"
  "Lean 4 proofs"
  "Kani proofs"
)
PR_CHECKS=(
  "Mutants (diff)"
)
OPTIONAL_CHECKS=(
  "Fuzz smoke"
)

usage() {
  cat <<'EOF'
Usage: factory/scripts/proof_report.sh <command> [args]

  wait
  collect [--sha SHA]
  generate [--fragments DIR] [--out DIR]
  comment --pr N [--report DIR]
  gate [--report DIR]
  skip-fragment <gate> --reason TEXT [--rerun CMD] [--tool NAME] [--version VER]
  local
EOF
}

log() { printf 'proof_report: %s\n' "$*"; }
die() { printf 'proof_report: error: %s\n' "$*" >&2; exit 1; }

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

resolve_sha() {
  if [[ -n "${PROOF_COMMIT:-}" ]]; then
    printf '%s' "$PROOF_COMMIT"
  elif [[ -n "${GITHUB_SHA:-}" ]]; then
    printf '%s' "$GITHUB_SHA"
  else
    git rev-parse HEAD
  fi
}

resolve_pr() {
  if [[ -n "${PROOF_PR_NUMBER:-}" ]]; then
    printf '%s' "$PROOF_PR_NUMBER"
  elif [[ -n "${GITHUB_EVENT_PATH:-}" && -f "${GITHUB_EVENT_PATH}" ]]; then
    jq -r '.pull_request.number // empty' "$GITHUB_EVENT_PATH"
  else
    printf ''
  fi
}

cmd_skip_fragment() {
  local gate="${1:-}"
  shift || true
  [[ -n "$gate" ]] || die "skip-fragment requires a gate name"
  local reason="" rerun="" tool_name="" tool_version=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --reason) reason="$2"; shift 2 ;;
      --rerun) rerun="$2"; shift 2 ;;
      --tool) tool_name="$2"; shift 2 ;;
      --version) tool_version="$2"; shift 2 ;;
      *) die "unknown skip-fragment option: $1" ;;
    esac
  done
  [[ -n "$reason" ]] || die "skip-fragment requires --reason"
  export PROOF_FRAGMENT_DIR="${PROOF_FRAGMENT_DIR:-$FRAGMENTS_DIR}"
  write_skipped_fragment "$gate" "$reason" "$rerun" "$tool_name" "$tool_version"
  log "wrote skipped fragment for $gate"
}

# --- wait -----------------------------------------------------------------

check_conclusion() {
  # Prints: pending|pass|fail|skipped|missing
  local name="$1"
  local sha="$2"
  local pr="$3"
  local row
  if [[ -n "$pr" ]]; then
    row="$(gh pr checks "$pr" --json name,state,bucket 2>/dev/null \
      | jq -c --arg n "$name" '[.[] | select(.name == $n)] | .[0] // empty' || true)"
  else
    row=""
  fi
  if [[ -z "$row" || "$row" == "null" ]]; then
    # Fallback: commit check-runs API
    local repo="${GITHUB_REPOSITORY:-}"
    if [[ -z "$repo" ]]; then
      repo="$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)"
    fi
    if [[ -n "$repo" ]]; then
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
    fi
  fi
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

cmd_wait() {
  require_cmd gh
  require_cmd jq
  local sha pr
  sha="$(resolve_sha)"
  pr="$(resolve_pr)"
  log "waiting for verification checks on ${sha} (pr=${pr:-none})"
  local required=("${CI_CHECKS[@]}")
  if [[ -n "$pr" ]]; then
    required+=("${PR_CHECKS[@]}")
  fi
  local start now elapsed
  start="$(date +%s)"
  while true; do
    now="$(date +%s)"
    elapsed=$((now - start))
    if [[ "$elapsed" -ge "$WAIT_TIMEOUT_SECS" ]]; then
      die "timed out after ${WAIT_TIMEOUT_SECS}s waiting for verification checks"
    fi

    local all_done=1
    local c status
    for c in "${required[@]}"; do
      status="$(check_conclusion "$c" "$sha" "$pr")"
      log "  [$status] $c"
      case "$status" in
        pending|missing) all_done=0 ;;
        fail)
          # Still wait for siblings so the report can include every fragment.
          ;;
      esac
    done

    # Optional fuzz: if still missing after required checks are done, treat as skipped.
    local fuzz_status mutants_status
    fuzz_status="$(check_conclusion "Fuzz smoke" "$sha" "$pr")"
    log "  [$fuzz_status] Fuzz smoke (optional)"
    if [[ -z "$pr" ]]; then
      mutants_status="$(check_conclusion "Mutants (diff)" "$sha" "$pr")"
      log "  [$mutants_status] Mutants (diff) (optional on push)"
    fi

    if [[ "$all_done" -eq 1 ]]; then
      if [[ "$fuzz_status" == "pending" ]]; then
        all_done=0
      fi
    fi

    if [[ "$all_done" -eq 1 ]]; then
      # Record optional absence for collect/generate.
      mkdir -p "$FRAGMENTS_DIR"
      export PROOF_FRAGMENT_DIR="$FRAGMENTS_DIR"
      export PROOF_COMMIT="$sha"
      if [[ "$fuzz_status" == "missing" || "$fuzz_status" == "skipped" ]]; then
        if [[ ! -f "$FRAGMENTS_DIR/fuzz.json" ]]; then
          write_skipped_fragment "fuzz" \
            "Fuzz workflow did not run for this head (path filter, push, or skipped)." \
            "./factory/scripts/fuzz.sh smoke" \
            "cargo-fuzz" ""
        fi
      fi
      if [[ -z "$pr" && ( "$mutants_status" == "missing" || "$mutants_status" == "skipped" ) ]]; then
        if [[ ! -f "$FRAGMENTS_DIR/mutants.json" ]]; then
          write_skipped_fragment "mutants" \
            "Mutants workflow did not run on push (PR-only diff gate)." \
            "./factory/scripts/mutants.sh diff" \
            "cargo-mutants" "25.3.1"
        fi
      fi
      log "verification checks settled"
      return 0
    fi
    sleep "$WAIT_POLL_SECS"
  done
}

# --- collect --------------------------------------------------------------

# Prefer a completed workflow run; fall back to in_progress/queued.
# Verification jobs (TLA/Lean/Kani) finish and upload proof-fragment-*
# artifacts while sibling jobs (e.g. Rust) keep the parent CI run
# in_progress — requiring completed-only missed those fragments.
latest_run_id() {
  local workflow="$1"
  local sha="$2"
  gh run list --workflow "$workflow" --commit "$sha" --limit 10 \
    --json databaseId,status,conclusion,event,createdAt \
    --jq '
      (
        [.[] | select(.status == "completed")]
        + [.[] | select(.status == "in_progress" or .status == "queued")]
      )
      | .[0].databaseId // empty'
}

download_fragments_from_run() {
  local run_id="$1"
  local dest="$2"
  [[ -n "$run_id" ]] || return 0
  mkdir -p "$dest"
  # Download all artifacts; ignore missing names.
  set +e
  gh run download "$run_id" --dir "$dest" 2>/tmp/proof_report_dl.err
  local rc=$?
  set -e
  if [[ "$rc" -ne 0 ]]; then
    log "note: gh run download $run_id rc=$rc ($(tr '\n' ' ' </tmp/proof_report_dl.err))"
  fi
}

flatten_fragments() {
  local src="$1"
  local dest="$2"
  mkdir -p "$dest"
  # Artifacts unpack into subdirs named after the artifact.
  find "$src" -type f -name '*.json' -print0 2>/dev/null \
    | while IFS= read -r -d '' f; do
        local base
        base="$(basename "$f")"
        case "$base" in
          tla.json|lean.json|kani.json|fuzz.json|mutants.json)
            cp -f "$f" "$dest/$base"
            log "collected $base"
            ;;
        esac
      done
}

required_fragments_present() {
  local gate
  for gate in tla lean kani; do
    [[ -f "$FRAGMENTS_DIR/${gate}.json" ]] || return 1
  done
  return 0
}

cmd_collect() {
  require_cmd gh
  require_cmd jq
  local sha
  sha="$(resolve_sha)"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --sha) sha="$2"; shift 2 ;;
      *) die "unknown collect option: $1" ;;
    esac
  done
  local staging="$REPORT_DIR/_artifact_staging"
  mkdir -p "$FRAGMENTS_DIR"

  # Retry: check-runs can report pass slightly before artifacts are listed,
  # and CI may still be in_progress while TLA/Lean/Kani fragments are ready.
  local collect_timeout_secs="${PROOF_COLLECT_TIMEOUT_SECS:-600}"
  local collect_poll_secs="${PROOF_COLLECT_POLL_SECS:-15}"
  local start now elapsed attempt=0
  start="$(date +%s)"
  while true; do
    attempt=$((attempt + 1))
    now="$(date +%s)"
    elapsed=$((now - start))
    rm -rf "$staging"
    mkdir -p "$staging"

    local ci_run mutants_run fuzz_run
    ci_run="$(latest_run_id "CI" "$sha")"
    mutants_run="$(latest_run_id "Mutation testing" "$sha")"
    fuzz_run="$(latest_run_id "Fuzz" "$sha")"
    log "attempt=$attempt CI run=$ci_run mutants run=$mutants_run fuzz run=$fuzz_run"

    download_fragments_from_run "$ci_run" "$staging/ci"
    download_fragments_from_run "$mutants_run" "$staging/mutants"
    download_fragments_from_run "$fuzz_run" "$staging/fuzz"

    flatten_fragments "$staging" "$FRAGMENTS_DIR"
    # Keep any locally written skip fragments (e.g. fuzz) if download missed them.
    log "fragments in $FRAGMENTS_DIR:"
    ls -la "$FRAGMENTS_DIR" || true

    if required_fragments_present; then
      log "required proof fragments present (tla/lean/kani)"
      return 0
    fi
    if [[ "$elapsed" -ge "$collect_timeout_secs" ]]; then
      log "warning: timed out after ${collect_timeout_secs}s waiting for tla/lean/kani fragments"
      return 0
    fi
    log "required fragments incomplete; retrying in ${collect_poll_secs}s"
    sleep "$collect_poll_secs"
  done
}

# --- generate -------------------------------------------------------------

fragment_or_missing() {
  local gate="$1"
  local path="$FRAGMENTS_DIR/${gate}.json"
  if [[ -f "$path" ]]; then
    cat "$path"
  else
    jq -n \
      --arg gate "$gate" \
      --arg commit "$(resolve_sha)" \
      '{
        gate: $gate,
        commit: $commit,
        status: "fail",
        summary: "missing proof fragment (verification job did not upload evidence)",
        rerun: "",
        tool: null,
        details: {reason: "missing_fragment"},
        artifact_hashes: {}
      }'
  fi
}

aggregate_status() {
  local statuses=("$@")
  local s
  for s in "${statuses[@]}"; do
    if [[ "$s" == "fail" ]]; then
      printf 'fail'
      return
    fi
  done
  printf 'pass'
}

render_gate_section() {
  local frag="$1"
  local gate status summary rerun tool_line
  gate="$(jq -r '.gate' <<<"$frag")"
  status="$(jq -r '.status' <<<"$frag")"
  summary="$(jq -r '.summary // ""' <<<"$frag")"
  rerun="$(jq -r '.rerun // ""' <<<"$frag")"
  tool_line="$(jq -r '
    if .tool == null then "_tool: (n/a)_"
    else
      "_tool: `\(.tool.name // "?")` `\(.tool.version // "?")`"
      + (if .tool.sha256 then " sha256=`\(.tool.sha256)`" else "" end)
      + "_"
    end' <<<"$frag")"

  printf '### %s — `%s`\n\n' "$gate" "$status"
  printf '%s\n\n' "$summary"
  printf '%s\n\n' "$tool_line"
  if [[ -n "$rerun" ]]; then
    printf 'Rerun:\n\n```bash\n%s\n```\n\n' "$rerun"
  fi

  case "$gate" in
    tla)
      jq -r '
        (.details.models // [])
        | if length == 0 then "_(no model rows)_"
          else
            "| Model | Expect | Result | States | Distinct | Invariants |\n|---|---|---|---:|---:|---|\n"
            + (map("| `\(.label)` | \(.expect) | **\(.result)** | \(.states) | \(.distinct) | \((.invariants // []) | join(", ")) |") | join("\n"))
          end' <<<"$frag"
      printf '\n'
      ;;
    lean)
      jq -r '
        "**Theorems checked:** \(.details.theorem_count // 0)\n\n"
        + "**sorry/admit:** \(.details.sorry_count // 0)\n\n"
        + (if (.details.theorems // []) | length > 0 then
            "<details><summary>Theorem list</summary>\n\n"
            + ((.details.theorems // []) | map("- `" + . + "`") | join("\n"))
            + "\n\n</details>\n"
          else "" end)' <<<"$frag"
      ;;
    kani)
      jq -r '
        (.details.harnesses // [])
        | if length == 0 then "_(no harness rows)_"
          else
            "| Harness | Package | Result |\n|---|---|---|\n"
            + (map("| `\(.name)` | `\(.package)` | **\(.result)** |") | join("\n"))
          end' <<<"$frag"
      printf '\n'
      ;;
    fuzz)
      jq -r '
        (.details.targets // [])
        | if length == 0 then "_(no fuzz targets / skipped)_"
          else
            "| Target | Seconds | Result |\n|---|---:|---|\n"
            + (map("| `\(.name)` | \(.secs) | **\(.result)** |") | join("\n"))
          end' <<<"$frag"
      printf '\n'
      ;;
    mutants)
      jq -r '
        (.details.packages // [])
        | if length == 0 then "_(no critical package sources changed, or skipped)_"
          else
            "| Package | Caught | Missed | Timeout | Result |\n|---|---:|---:|---:|---|\n"
            + (map("| `\(.name)` | \(.caught) | \(.missed) | \(.timeout) | **\(.result)** |") | join("\n"))
          end' <<<"$frag"
      printf '\n'
      ;;
  esac

  local hashes
  hashes="$(jq -r '
    .artifact_hashes // {}
    | to_entries
    | if length == 0 then empty
      else
        "**Artifact hashes:**\n\n"
        + (map("- `\(.key)`: `\(.value)`") | join("\n"))
      end' <<<"$frag")"
  if [[ -n "$hashes" ]]; then
    printf '%s\n\n' "$hashes"
  fi
}

cmd_generate() {
  require_cmd jq
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --fragments) FRAGMENTS_DIR="$2"; shift 2 ;;
      --out) REPORT_DIR="$2"; shift 2 ;;
      *) die "unknown generate option: $1" ;;
    esac
  done
  mkdir -p "$REPORT_DIR"
  local sha
  sha="$(resolve_sha)"
  local pr
  pr="$(resolve_pr)"

  local tla lean kani fuzz mutants
  tla="$(fragment_or_missing tla)"
  lean="$(fragment_or_missing lean)"
  kani="$(fragment_or_missing kani)"
  fuzz="$(fragment_or_missing fuzz)"
  mutants="$(fragment_or_missing mutants)"

  local st_tla st_lean st_kani st_fuzz st_mutants
  st_tla="$(jq -r '.status' <<<"$tla")"
  st_lean="$(jq -r '.status' <<<"$lean")"
  st_kani="$(jq -r '.status' <<<"$kani")"
  st_fuzz="$(jq -r '.status' <<<"$fuzz")"
  st_mutants="$(jq -r '.status' <<<"$mutants")"

  # Skipped optional fuzz does not fail the aggregate; missing/fail does.
  local agg_inputs=("$st_tla" "$st_lean" "$st_kani" "$st_mutants")
  if [[ "$st_fuzz" == "fail" ]]; then
    agg_inputs+=("fail")
  fi
  local agg
  agg="$(aggregate_status "${agg_inputs[@]}")"

  local generated_at
  generated_at="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

  jq -n \
    --arg sha "$sha" \
    --arg pr "$pr" \
    --arg agg "$agg" \
    --arg generated_at "$generated_at" \
    --argjson tla "$tla" \
    --argjson lean "$lean" \
    --argjson kani "$kani" \
    --argjson fuzz "$fuzz" \
    --argjson mutants "$mutants" \
    '{
      schema_version: 1,
      generated_at: $generated_at,
      commit: $sha,
      pr: (if $pr == "" then null else ($pr | tonumber) end),
      aggregate_status: $agg,
      gates: {
        tla: $tla,
        lean: $lean,
        kani: $kani,
        fuzz: $fuzz,
        mutants: $mutants
      }
    }' >"$REPORT_DIR/report.json"

  {
    printf '%s\n' "$STICKY_MARKER"
    printf '# Solum proof report\n\n'
    printf -- '- **Aggregate:** `%s`\n' "$agg"
    printf -- '- **Commit:** `%s`\n' "$sha"
    if [[ -n "$pr" ]]; then
      printf -- '- **PR:** #%s\n' "$pr"
    fi
    printf -- '- **Generated (UTC):** %s\n\n' "$generated_at"
    printf '## Summary\n\n'
    printf '| Gate | Status |\n|---|---|\n'
    printf '| TLA+ / TLC | `%s` |\n' "$st_tla"
    printf '| Lean 4 | `%s` |\n' "$st_lean"
    printf '| Kani | `%s` |\n' "$st_kani"
    printf '| Fuzz smoke | `%s` |\n' "$st_fuzz"
    printf '| cargo-mutants (diff) | `%s` |\n\n' "$st_mutants"
    printf '## Gates\n\n'
    render_gate_section "$tla"
    render_gate_section "$lean"
    render_gate_section "$kani"
    render_gate_section "$fuzz"
    render_gate_section "$mutants"
    printf '## Reproduce locally\n\n'
    printf '```bash\n'
    printf './factory/scripts/tla_check.sh\n'
    printf './factory/scripts/lean_check.sh\n'
    printf './factory/scripts/kani.sh\n'
    printf './factory/scripts/fuzz.sh smoke\n'
    printf './factory/scripts/mutants.sh diff\n'
    printf 'PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/proof_report.sh local\n'
    printf '```\n'
  } >"$REPORT_DIR/REPORT.md"

  # Hash the report itself for the artifact manifest.
  local report_sha
  report_sha="$(proof_sha256 "$REPORT_DIR/report.json")"
  jq -n --arg report_json "$report_sha" --arg report_md "$(proof_sha256 "$REPORT_DIR/REPORT.md")" \
    '{ "report.json": $report_json, "REPORT.md": $report_md }' >"$REPORT_DIR/hashes.json"

  log "wrote $REPORT_DIR/REPORT.md (aggregate=$agg)"
}

# --- comment --------------------------------------------------------------

cmd_comment() {
  require_cmd gh
  require_cmd jq
  local pr="" report="$REPORT_DIR"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --pr) pr="$2"; shift 2 ;;
      --report) report="$2"; shift 2 ;;
      *) die "unknown comment option: $1" ;;
    esac
  done
  [[ -n "$pr" ]] || pr="$(resolve_pr)"
  [[ -n "$pr" ]] || die "comment requires --pr or a pull_request event"
  [[ -f "$report/REPORT.md" ]] || die "missing $report/REPORT.md (run generate first)"

  local repo="${GITHUB_REPOSITORY:-}"
  if [[ -z "$repo" ]]; then
    repo="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
  fi

  local body
  body="$(cat "$report/REPORT.md")"
  # GitHub issue comment body limit is ~65536; truncate details if needed.
  local body_len=${#body}
  if [[ "$body_len" -gt 60000 ]]; then
    body="$(head -c 58000 <<<"$body")"$'\n\n'"_(truncated for GitHub comment size; see proof-report artifact)_"$'\n'"$STICKY_MARKER"
  fi

  local existing
  existing="$(gh api "repos/${repo}/issues/${pr}/comments" --paginate \
    | jq -r --arg m "$STICKY_MARKER" \
      '[.[] | select(.body | contains($m))] | .[0].id // empty')"

  if [[ -n "$existing" ]]; then
    log "updating sticky comment $existing on PR #$pr"
    # Prefer --input JSON to avoid arg length / escaping issues.
    jq -n --arg body "$body" '{body: $body}' \
      | gh api -X PATCH "repos/${repo}/issues/comments/${existing}" --input -
  else
    log "creating sticky comment on PR #$pr"
    jq -n --arg body "$body" '{body: $body}' \
      | gh api -X POST "repos/${repo}/issues/${pr}/comments" --input -
  fi
}

# --- gate -----------------------------------------------------------------

cmd_gate() {
  require_cmd jq
  local report="$REPORT_DIR"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --report) report="$2"; shift 2 ;;
      *) die "unknown gate option: $1" ;;
    esac
  done
  [[ -f "$report/report.json" ]] || die "missing $report/report.json"
  local agg
  agg="$(jq -r '.aggregate_status' "$report/report.json")"
  if [[ "$agg" != "pass" ]]; then
    log "aggregate gate FAILED ($agg)"
    jq -r '
      .gates
      | to_entries[]
      | select(.value.status == "fail")
      | "  - \(.key): \(.value.summary // "fail")"
    ' "$report/report.json" >&2 || true
    exit 1
  fi
  log "aggregate gate ok"
}

cmd_local() {
  export PROOF_FRAGMENT_DIR="${PROOF_FRAGMENT_DIR:-$FRAGMENTS_DIR}"
  FRAGMENTS_DIR="$PROOF_FRAGMENT_DIR"
  cmd_generate "$@"
}

main() {
  local cmd="${1:-}"
  shift || true
  case "$cmd" in
    wait) cmd_wait "$@" ;;
    collect) cmd_collect "$@" ;;
    generate) cmd_generate "$@" ;;
    comment) cmd_comment "$@" ;;
    gate) cmd_gate "$@" ;;
    skip-fragment) cmd_skip_fragment "$@" ;;
    local) cmd_local "$@" ;;
    -h|--help|help|"") usage; [[ -n "$cmd" ]] || exit 1; exit 0 ;;
    *) die "unknown command: $cmd" ;;
  esac
}

main "$@"
