#!/usr/bin/env bash
# Compute cheap refactor signals for the factory foreman.
#
# Usage:
#   factory/scripts/refactor_signals.sh [--output PATH] [--skip-clippy] [--churn-days N]
#
# Writes JSON (default: refactor-signals.json) and a human summary to stdout.
# Never opens GitHub issues — decision + filing belong to the foreman.
#
# Tools: bash, git, find, awk, sort, uniq, wc, sha256sum/shasum, jq;
# optional: cargo+clippy, tokei, gh. Zero Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

OUTPUT="${REFACTOR_SIGNALS_OUTPUT:-refactor-signals.json}"
SKIP_CLIPPY=0
CHURN_DAYS="${REFACTOR_CHURN_DAYS:-90}"
TOP_N=15
LARGE_FILE_LINES=400
DUP_MIN_LINE_LEN=40
DUP_MIN_HITS=2

while [[ $# -gt 0 ]]; do
  case "$1" in
    --output)
      OUTPUT="${2:?}"
      shift 2
      ;;
    --skip-clippy)
      SKIP_CLIPPY=1
      shift
      ;;
    --churn-days)
      CHURN_DAYS="${2:?}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *)
      echo "refactor_signals.sh: unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "refactor_signals.sh: missing required command: $1" >&2
    exit 1
  }
}

require_cmd git
require_cmd jq
require_cmd awk
require_cmd sort
require_cmd uniq
require_cmd find
require_cmd wc

hash_cmd() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum
  else
    shasum -a 256
  fi
}

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

generated_at="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
git_sha="$(git rev-parse HEAD 2>/dev/null || echo unknown)"
git_branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo unknown)"

# --- churn hotspots (added+deleted lines by path, last CHURN_DAYS) ---
since_date="$(date -u -d "${CHURN_DAYS} days ago" +%Y-%m-%d 2>/dev/null \
  || date -u -v-"${CHURN_DAYS}"d +%Y-%m-%d 2>/dev/null \
  || echo "")"
: >"$TMP/churn.tsv"
if [[ -n "$since_date" ]]; then
  git log --since="$since_date" --numstat --pretty=format: -- \
    'backend/crates/**/*.rs' 'frontend/**' 'factory/**' 2>/dev/null \
    | awk 'NF==3 && $1 ~ /^[0-9]+$/ && $2 ~ /^[0-9]+$/ {
        # Skip lockfiles and generated noise — keep product/factory source signal.
        if ($3 ~ /(^|\/)(Cargo\.lock|package-lock\.json|pnpm-lock\.yaml|yarn\.lock)$/) next
        if ($3 ~ /\.(lock|bin)$/) next
        add[$3]+=$1; del[$3]+=$2; files[$3]=1
      }
      END {
        for (f in files) printf "%d\t%d\t%d\t%s\n", add[f]+del[f], add[f], del[f], f
      }' \
    | sort -nr \
    | head -n "$TOP_N" >"$TMP/churn.tsv" || true
fi

jq -n --rawfile raw "$TMP/churn.tsv" '
  ($raw | split("\n") | map(select(length>0)) | map(split("\t"))
    | map(select(length>=4)
      | {path: .[3], churn: (.[0]|tonumber), added: (.[1]|tonumber), deleted: (.[2]|tonumber)}))
' >"$TMP/churn.json"

# --- file size outliers ---
: >"$TMP/sizes.tsv"
find backend/crates -type f -name '*.rs' -print0 2>/dev/null \
  | xargs -0 wc -l 2>/dev/null \
  | awk '$2 != "total" {print $1 "\t" $2}' \
  | sort -nr \
  | head -n "$TOP_N" >"$TMP/sizes.tsv" || true

jq -n --rawfile raw "$TMP/sizes.tsv" --argjson thresh "$LARGE_FILE_LINES" '
  ($raw | split("\n") | map(select(length>0)) | map(split("\t"))
    | map(select(length>=2)
      | {path: .[1], lines: (.[0]|tonumber), over_threshold: ((.[0]|tonumber) >= $thresh)}))
' >"$TMP/sizes.json"

# --- rough function size (lines between `fn ` declarations in .rs files) ---
: >"$TMP/fns.tsv"
while IFS= read -r -d '' f; do
  awk -v file="$f" '
    /^[[:space:]]*(pub([[:space:]]+|\()|async[[:space:]]+|const[[:space:]]+|unsafe[[:space:]]+)*fn[[:space:]]+/ {
      if (name != "") {
        len = NR - start
        if (len >= 80) printf "%d\t%s\t%s\n", len, file, name
      }
      name = $0
      gsub(/^[[:space:]]+/, "", name)
      if (length(name) > 80) name = substr(name, 1, 80) "…"
      start = NR
    }
    END {
      if (name != "") {
        len = NR - start + 1
        if (len >= 80) printf "%d\t%s\t%s\n", len, file, name
      }
    }
  ' "$f"
done < <(find backend/crates -type f -name '*.rs' -print0 2>/dev/null) \
  | sort -nr \
  | head -n "$TOP_N" >"$TMP/fns.tsv" || true

jq -n --rawfile raw "$TMP/fns.tsv" '
  ($raw | split("\n") | map(select(length>0)) | map(split("\t"))
    | map(select(length>=3)
      | {lines: (.[0]|tonumber), path: .[1], signature: .[2]}))
' >"$TMP/fns.json"

# --- tokei (optional) ---
if command -v tokei >/dev/null 2>&1; then
  tokei -o json backend/crates frontend factory 2>/dev/null >"$TMP/tokei.json" || echo '{}' >"$TMP/tokei.json"
else
  echo 'null' >"$TMP/tokei.json"
fi

# --- duplication: identical long lines appearing in 2+ files ---
: >"$TMP/dup_lines.txt"
find backend/crates -type f -name '*.rs' -print0 2>/dev/null \
  | while IFS= read -r -d '' f; do
      # Strip leading whitespace; skip short / brace-only lines.
      awk -v f="$f" -v min="$DUP_MIN_LINE_LEN" '
        {
          line=$0
          sub(/^[[:space:]]+/, "", line)
          if (length(line) < min) next
          if (line ~ /^(\/\/|\/\*|\*|\{|\}|;|,|\))/) next
          print line "\t" f
        }' "$f"
    done \
  | sort \
  | awk -F'\t' '
      {
        key=$1; file=$2
        if (key == prev) {
          files[file]=1
          count++
        } else {
          if (count >= 2 && length(files) >= 2) {
            n=0; list=""
            for (f in files) { n++; list=list (n>1?", ":"") f }
            printf "%d\t%d\t%s\t%s\n", count, length(files), prev, list
          }
          delete files
          files[file]=1
          count=1
          prev=key
        }
      }
      END {
        if (count >= 2 && length(files) >= 2) {
          n=0; list=""
          for (f in files) { n++; list=list (n>1?", ":"") f }
          printf "%d\t%d\t%s\t%s\n", count, length(files), prev, list
        }
      }' \
  | sort -nr \
  | head -n "$TOP_N" >"$TMP/dup_lines.txt" || true

jq -n --rawfile raw "$TMP/dup_lines.txt" '
  ($raw | split("\n") | map(select(length>0)) | map(split("\t"))
    | map(select(length>=4)
      | {occurrences: (.[0]|tonumber), files: (.[1]|tonumber),
         line: .[2], paths: .[3]}))
' >"$TMP/dups.json"

# --- clippy warning count (optional; CI runs it weekly) ---
clippy_warnings=0
clippy_status="skipped"
if [[ "$SKIP_CLIPPY" -eq 0 ]] && command -v cargo >/dev/null 2>&1; then
  clippy_status="ok"
  set +e
  cargo clippy --workspace --message-format=json 2>"$TMP/clippy.err" \
    | jq -s '[.[] | select(.reason=="compiler-message")
              | select(.message.level=="warning")] | length' >"$TMP/clippy.count"
  clippy_rc=${PIPESTATUS[0]}
  set -e
  if [[ -s "$TMP/clippy.count" ]]; then
    clippy_warnings="$(cat "$TMP/clippy.count")"
  fi
  if [[ "$clippy_rc" -ne 0 && "$clippy_warnings" -eq 0 ]]; then
    # Deny-warnings workspace may fail the build; still try to count from stderr.
    clippy_status="clippy_exited_${clippy_rc}"
    clippy_warnings="$(grep -cE '^warning:' "$TMP/clippy.err" 2>/dev/null || echo 0)"
  fi
fi

# --- surviving mutants from last local/CI report if present ---
mutants_available=false
mutants_missed_total=0
: >"$TMP/mutants_pkgs.json"
echo '[]' >"$TMP/mutants_pkgs.json"
if [[ -d mutants.out ]]; then
  mutants_available=true
  : >"$TMP/mut_rows.jsonl"
  while IFS= read -r -d '' outcomes; do
    pkg="$(basename "$(dirname "$(dirname "$outcomes")")")"
    # Prefer aggregate layout: mutants.out/aggregate/<pkg>.outcomes.json
    if [[ "$outcomes" == *"/aggregate/"* ]]; then
      pkg="$(basename "$outcomes" .outcomes.json)"
    elif [[ "$(basename "$(dirname "$outcomes")")" == "mutants.out" ]]; then
      pkg="$(basename "$(dirname "$(dirname "$outcomes")")")"
    fi
    missed="$(jq -r '.missed // 0' "$outcomes" 2>/dev/null || echo 0)"
    timeout="$(jq -r '.timeout // 0' "$outcomes" 2>/dev/null || echo 0)"
    caught="$(jq -r '.caught // 0' "$outcomes" 2>/dev/null || echo 0)"
    jq -n --arg pkg "$pkg" --argjson missed "$missed" --argjson timeout "$timeout" \
      --argjson caught "$caught" \
      '{package:$pkg, missed:$missed, timeout:$timeout, caught:$caught}' \
      >>"$TMP/mut_rows.jsonl"
    mutants_missed_total=$((mutants_missed_total + missed))
  done < <(find mutants.out -type f \( -name outcomes.json -o -name '*.outcomes.json' \) -print0 2>/dev/null)
  if [[ -s "$TMP/mut_rows.jsonl" ]]; then
    jq -s '.' "$TMP/mut_rows.jsonl" >"$TMP/mutants_pkgs.json"
  fi
fi

# --- fix-commit path hotspots ---
: >"$TMP/bugs.tsv"
if [[ -n "$since_date" ]]; then
  git log --since="$since_date" --name-only --pretty=format: \
    --grep='fix\|bug\|regress\|panic\|CVE' -i -- \
    backend/crates 2>/dev/null \
    | awk 'NF && $0 !~ /^\s*$/ {c[$0]++} END {for (f in c) print c[f] "\t" f}' \
    | sort -nr \
    | head -n "$TOP_N" >"$TMP/bugs.tsv" || true
fi

jq -n --rawfile raw "$TMP/bugs.tsv" '
  ($raw | split("\n") | map(select(length>0)) | map(split("\t"))
    | map(select(length>=2) | {commits: (.[0]|tonumber), path: .[1]}))
' >"$TMP/bugs.json"

# --- open verification / P0 / refactor issue counts (gh optional) ---
open_refactor=0
open_p0=0
open_mutation_findings=0
open_fuzz_findings=0
gh_status="unavailable"
if command -v gh >/dev/null 2>&1; then
  gh_status="ok"
  set +e
  open_refactor="$(gh issue list --label refactor --state open --json number --jq 'length' 2>/dev/null || echo 0)"
  open_mutation_findings="$(gh issue list --label mutation-finding --state open --json number --jq 'length' 2>/dev/null || echo 0)"
  open_fuzz_findings="$(gh issue list --label fuzz-finding --state open --json number --jq 'length' 2>/dev/null || echo 0)"
  # P0: label or title prefix
  open_p0="$(gh issue list --state open --json number,title,labels --jq '
    [.[] | select(
      ((.labels // []) | map(.name) | map(ascii_downcase) | any(. == "p0" or . == "priority:p0"))
      or (.title | test("^\\[P0\\]"; "i"))
    )] | length
  ' 2>/dev/null || echo 0)"
  set -e
fi

# --- boundary drift: Rust outside backend/, Python outside factory/, Node markers ---
: >"$TMP/drift.txt"
while IFS= read -r -d '' f; do
  rel="${f#./}"
  case "$rel" in
    backend/*|factory/fuzz/*|target/*|.git/*) ;;
    *)
      echo "rust_outside_backend:$rel" >>"$TMP/drift.txt"
      ;;
  esac
done < <(find . -type f -name '*.rs' \
  ! -path './target/*' ! -path './.git/*' ! -path './backend/*' \
  ! -path './factory/fuzz/*' -print0 2>/dev/null)

while IFS= read -r -d '' f; do
  rel="${f#./}"
  case "$rel" in
    factory/scripts/*) ;;
    *)
      echo "python_outside_factory_scripts:$rel" >>"$TMP/drift.txt"
      ;;
  esac
done < <(find . -type f -name '*.py' \
  ! -path './target/*' ! -path './.git/*' ! -path './factory/scripts/*' -print0 2>/dev/null)

for marker in package.json package-lock.json pnpm-lock.yaml yarn.lock node_modules; do
  if [[ -e "$marker" ]] || [[ -e "frontend/$marker" ]] || [[ -e "backend/$marker" ]]; then
    echo "node_marker:$marker" >>"$TMP/drift.txt"
  fi
done

# frontend should stay plain assets (no .rs)
if find frontend -type f -name '*.rs' 2>/dev/null | grep -q .; then
  echo "rust_inside_frontend" >>"$TMP/drift.txt"
fi

jq -n --rawfile raw "$TMP/drift.txt" '
  ($raw | split("\n") | map(select(length>0)))
' >"$TMP/drift.json"

# --- assemble ---
jq -n \
  --arg generated_at "$generated_at" \
  --arg git_sha "$git_sha" \
  --arg git_branch "$git_branch" \
  --argjson churn_days "$CHURN_DAYS" \
  --slurpfile churn "$TMP/churn.json" \
  --slurpfile large_files "$TMP/sizes.json" \
  --slurpfile large_fns "$TMP/fns.json" \
  --slurpfile tokei "$TMP/tokei.json" \
  --slurpfile duplication "$TMP/dups.json" \
  --argjson clippy_warnings "$clippy_warnings" \
  --arg clippy_status "$clippy_status" \
  --argjson mutants_available "$mutants_available" \
  --argjson mutants_missed_total "$mutants_missed_total" \
  --slurpfile mutants_packages "$TMP/mutants_pkgs.json" \
  --slurpfile bug_hotspots "$TMP/bugs.json" \
  --argjson open_refactor_issues "$open_refactor" \
  --argjson open_p0_bugs "$open_p0" \
  --argjson open_mutation_findings "$open_mutation_findings" \
  --argjson open_fuzz_findings "$open_fuzz_findings" \
  --arg gh_status "$gh_status" \
  --slurpfile boundary_drift "$TMP/drift.json" \
  '{
     schema_version: 1,
     generated_at: $generated_at,
     git_sha: $git_sha,
     git_branch: $git_branch,
     note: "Signals only. The factory foreman decides whether to file a single focused `refactor` issue. This job must not open issues.",
     churn: {days: $churn_days, hotspots: $churn[0]},
     size: {large_files: $large_files[0], large_functions: $large_fns[0], tokei: $tokei[0]},
     duplication: {long_line_clones: $duplication[0]},
     clippy: {status: $clippy_status, warning_count: $clippy_warnings},
     mutants: {
       available: $mutants_available,
       missed_total: $mutants_missed_total,
       packages: $mutants_packages[0]
     },
     bug_hotspots: $bug_hotspots[0],
     open_findings: {
       gh_status: $gh_status,
       refactor_issues: $open_refactor_issues,
       p0_bugs: $open_p0_bugs,
       mutation_findings: $open_mutation_findings,
       fuzz_findings: $open_fuzz_findings
     },
     boundary_drift: $boundary_drift[0]
   }' >"$OUTPUT"

# Human summary (also useful for GitHub Job Summary)
{
  echo "## Refactor signals"
  echo
  echo "- generated_at: \`$generated_at\`"
  echo "- git: \`$git_branch\` @ \`${git_sha:0:12}\`"
  echo "- churn window: ${CHURN_DAYS}d"
  echo "- clippy warnings: ${clippy_warnings} (${clippy_status})"
  echo "- mutants available: ${mutants_available} (missed_total=${mutants_missed_total})"
  echo "- open refactor issues: ${open_refactor}"
  echo "- open P0 bugs: ${open_p0}"
  echo "- open mutation/fuzz findings: ${open_mutation_findings}/${open_fuzz_findings}"
  echo "- boundary drift entries: $(jq 'length' "$TMP/drift.json")"
  echo
  echo "### Top churn"
  jq -r '.churn.hotspots[:8][]? | "- `\(.path)` churn=\(.churn) (+\(.added)/-\(.deleted))"' "$OUTPUT" \
    || echo "- (none)"
  echo
  echo "### Largest files"
  jq -r '.size.large_files[:8][]? | "- `\(.path)` lines=\(.lines)"' "$OUTPUT" \
    || echo "- (none)"
  echo
  echo "### Duplication samples"
  jq -r '.duplication.long_line_clones[:5][]? | "- \(.files) files, \(.occurrences) hits: `\(.line[:60])…`"' "$OUTPUT" \
    || echo "- (none)"
  echo
  echo "Artifact: \`$OUTPUT\` — foreman reads this; **no issues opened by this job**."
} | tee "$TMP/summary.md"

echo "refactor_signals.sh: wrote $OUTPUT" >&2
