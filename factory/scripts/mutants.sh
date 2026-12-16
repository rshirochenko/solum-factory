#!/usr/bin/env bash
# Mutation testing gate for solum-factory (cargo-mutants).
#
# Modes:
#   diff       — PR mode: mutate only code touched by a git diff; fail on missed
#                mutants in critical crates (default for CI pull_request).
#   full       — Nightly/local: run every mutant in each critical crate, write
#                mutants.out/, enforce per-crate score thresholds.
#   threshold  — Re-check an existing mutants.out (or outcomes JSON) against
#                factory/docs/mutation-thresholds.json without re-running mutants.
#   install    — Install the pinned cargo-mutants version (cargo-binstall preferred).
#
# Hard constraints: shell + Rust + jq only (no Node; no Python in router path).
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

CARGO_MUTANTS_VERSION="${CARGO_MUTANTS_VERSION:-25.3.1}"
MUTANTS_FRAGMENT_ROWS="$(mktemp)"
trap 'rm -f "$MUTANTS_FRAGMENT_ROWS"' EXIT

record_mutants_pkg() {
  local name="$1" caught="$2" missed="$3" timeout="$4" result="$5"
  proof_fragment_enabled || return 0
  jq -n \
    --arg name "$name" \
    --argjson caught "$caught" \
    --argjson missed "$missed" \
    --argjson timeout "$timeout" \
    --arg result "$result" \
    '{name:$name, caught:$caught, missed:$missed, timeout:$timeout, result:$result}' \
    >>"$MUTANTS_FRAGMENT_ROWS"
}

write_mutants_fragment() {
  local status="$1"
  local summary="$2"
  proof_fragment_enabled || return 0
  local packages
  if [[ -s "$MUTANTS_FRAGMENT_ROWS" ]]; then
    packages="$(jq -s '.' "$MUTANTS_FRAGMENT_ROWS")"
  else
    packages='[]'
  fi
  local tool_ver
  tool_ver="$(cargo mutants --version 2>/dev/null | awk '{print $2}' || printf '%s' "$CARGO_MUTANTS_VERSION")"
  local body
  body="$(jq -n \
    --arg status "$status" \
    --arg summary "$summary" \
    --arg rerun "./factory/scripts/mutants.sh diff" \
    --arg version "$tool_ver" \
    --argjson packages "$packages" \
    '{
      status: $status,
      summary: $summary,
      rerun: $rerun,
      tool: {name: "cargo-mutants", version: $version},
      details: {packages: $packages, mode: "diff"},
      artifact_hashes: {}
    }')"
  write_proof_fragment "mutants" "$body"
}
THRESHOLDS_FILE="${MUTANTS_THRESHOLDS:-$FACTORY_ROOT/docs/mutation-thresholds.json}"
OUTPUT_ROOT="${MUTANTS_OUTPUT:-$ROOT/mutants.out}"
JOBS="${CARGO_MUTANTS_JOBS:-2}"
CRITICAL_DEFAULT=(
  router-core
  router-serving
  router-classifier
  router-hmm
  router-sse
  router-auth
  router-telemetry
  router-api
)

usage() {
  cat <<'EOF'
Usage: factory/scripts/mutants.sh <diff|full|threshold|install> [options]

  diff [--base REF] [--head REF] [--packages LIST]
      Run cargo mutants --in-diff against REF...HEAD (default origin/main...HEAD).
      Fails if any missed/timeout mutant appears in a critical package.

  full [--packages LIST] [--output DIR]
      Full mutation run per critical package. Enforces factory/docs/mutation-thresholds.json.

  threshold [--outcomes PATH] [--package NAME]
      Score one outcomes.json (or each package under --output) against thresholds.

  install
      Install cargo-mutants@$CARGO_MUTANTS_VERSION via cargo-binstall or
      cargo install --locked.
EOF
}

log() { printf 'mutants.sh: %s\n' "$*"; }
die() { printf 'mutants.sh: error: %s\n' "$*" >&2; exit 1; }

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

ensure_mutants() {
  if command -v cargo-mutants >/dev/null 2>&1; then
    local have
    have="$(cargo mutants --version 2>/dev/null | awk '{print $2}')"
    if [[ "$have" == "$CARGO_MUTANTS_VERSION" ]]; then
      return 0
    fi
    log "cargo-mutants $have found; want $CARGO_MUTANTS_VERSION — reinstalling"
  fi
  install_mutants
}

install_mutants() {
  require_cmd cargo
  if command -v cargo-binstall >/dev/null 2>&1; then
    cargo binstall -y "cargo-mutants@${CARGO_MUTANTS_VERSION}"
  else
    log "cargo-binstall unavailable; using cargo install --locked (slower)"
    cargo install cargo-mutants --locked --version "$CARGO_MUTANTS_VERSION"
  fi
  cargo mutants --version | grep -F "$CARGO_MUTANTS_VERSION" >/dev/null \
    || die "installed cargo-mutants version mismatch"
}

critical_packages() {
  if [[ -n "${MUTANTS_PACKAGES:-}" ]]; then
    # shellcheck disable=SC2206
    CRITICAL_PACKAGES=(${MUTANTS_PACKAGES//,/ })
  elif [[ -f "$THRESHOLDS_FILE" ]]; then
    mapfile -t CRITICAL_PACKAGES < <(jq -r '.packages | keys[]' "$THRESHOLDS_FILE")
  else
    CRITICAL_PACKAGES=("${CRITICAL_DEFAULT[@]}")
  fi
  [[ ${#CRITICAL_PACKAGES[@]} -gt 0 ]] || die "no critical packages configured"
}

# Mutation score = caught / (caught + missed + timeout). Unviable excluded.
score_pct() {
  local caught="$1" missed="$2" timeout="$3"
  local denom=$((caught + missed + timeout))
  if [[ "$denom" -eq 0 ]]; then
    printf '100.0'
    return
  fi
  # integer math with one decimal via awk
  awk -v c="$caught" -v d="$denom" 'BEGIN { printf "%.1f", (100.0 * c) / d }'
}

check_threshold() {
  local pkg="$1"
  local outcomes="$2"
  [[ -f "$outcomes" ]] || die "outcomes missing for $pkg: $outcomes"
  [[ -f "$THRESHOLDS_FILE" ]] || die "thresholds file missing: $THRESHOLDS_FILE"

  local caught missed timeout unviable total score min_score
  caught="$(jq -r '.caught // 0' "$outcomes")"
  missed="$(jq -r '.missed // 0' "$outcomes")"
  timeout="$(jq -r '.timeout // 0' "$outcomes")"
  unviable="$(jq -r '.unviable // 0' "$outcomes")"
  total="$(jq -r '.total_mutants // 0' "$outcomes")"
  score="$(score_pct "$caught" "$missed" "$timeout")"
  min_score="$(jq -r --arg p "$pkg" '.packages[$p].min_score // empty' "$THRESHOLDS_FILE")"
  [[ -n "$min_score" ]] || die "no threshold for package $pkg in $THRESHOLDS_FILE"

  local allow_missed
  allow_missed="$(jq -r --arg p "$pkg" '.packages[$p].max_missed // 0' "$THRESHOLDS_FILE")"

  log "$pkg: total=$total caught=$caught missed=$missed timeout=$timeout unviable=$unviable score=${score}% (min ${min_score}%, max_missed=${allow_missed})"

  if ! awk -v s="$score" -v m="$min_score" 'BEGIN { exit !(s+0 >= m+0) }'; then
    log "$pkg mutation score ${score}% below threshold ${min_score}%"
    return 1
  fi

  if [[ "$missed" -gt "$allow_missed" ]]; then
    log "$pkg missed=$missed exceeds max_missed=$allow_missed"
    return 1
  fi
  return 0
}

run_package_full() {
  local pkg="$1"
  local out_dir="$2/$pkg"
  mkdir -p "$out_dir"
  log "full run: $pkg → $out_dir"
  # cargo-mutants exits non-zero when missed mutants remain; we still want outcomes.
  set +e
  cargo mutants \
    -p "$pkg" \
    -j "$JOBS" \
    --no-shuffle \
    --output "$out_dir" \
    2>&1 | tee "$out_dir/run.log"
  local rc=${PIPESTATUS[0]}
  set -e
  if [[ ! -f "$out_dir/mutants.out/outcomes.json" ]]; then
    log "$pkg: no outcomes.json (rc=$rc)"
    return 1
  fi
  mkdir -p "$2/aggregate"
  cp -f "$out_dir/mutants.out/outcomes.json" "$2/aggregate/${pkg}.outcomes.json"
  if [[ -f "$out_dir/mutants.out/missed.txt" ]]; then
    cp -f "$out_dir/mutants.out/missed.txt" "$2/aggregate/${pkg}.missed.txt"
  fi
  if ! check_threshold "$pkg" "$out_dir/mutants.out/outcomes.json"; then
    return 1
  fi
  return 0
}

cmd_installcmd_install() {
  install_mutants
  log "installed cargo-mutants $(cargo mutants --version)"
}

cmd_full() {
  local packages_override=""
  local output="$OUTPUT_ROOT"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --packages) packages_override="$2"; shift 2 ;;
      --output) output="$2"; shift 2 ;;
      -h|--help) usage; exit 0 ;;
      *) die "unknown full option: $1" ;;
    esac
  done
  ensure_mutants
  require_cmd jq
  if [[ -n "$packages_override" ]]; then
    MUTANTS_PACKAGES="$packages_override"
  fi
  critical_packages
  mkdir -p "$output"
  local pkg
  local failed=0
  for pkg in "${CRITICAL_PACKAGES[@]}"; do
    # Continue across packages so weekly artifacts cover every crate even if one fails.
    if ! run_package_full "$pkg" "$output"; then
      failed=1
    fi
  done || true
  [[ "$failed" -eq 0 ]] || die "one or more packages failed threshold check"
  log "full mutation run ok"
}

cmd_diff() {
  local base="${MUTANTS_DIFF_BASE:-origin/main}"
  local head_ref="${MUTANTS_DIFF_HEAD:-HEAD}"
  local packages_override=""
  local output="$OUTPUT_ROOT/diff"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --base) base="$2"; shift 2 ;;
      --head) head_ref="$2"; shift 2 ;;
      --packages) packages_override="$2"; shift 2 ;;
      --output) output="$2"; shift 2 ;;
      -h|--help) usage; exit 0 ;;
      *) die "unknown diff option: $1" ;;
    esac
  done
  ensure_mutants
  require_cmd jq
  require_cmd git

  if [[ -n "$packages_override" ]]; then
    MUTANTS_PACKAGES="$packages_override"
  fi
  critical_packages

  # Resolve base for shallow CI checkouts.
  if ! git rev-parse --verify "$base" >/dev/null 2>&1; then
    log "fetching $base"
    git fetch --no-tags --depth=1 origin "${base#origin/}" || true
  fi

  mkdir -p "$output"
  local pkg failed=0 any=0
  for pkg in "${CRITICAL_PACKAGES[@]}"; do
    # Scope --in-diff to this package only, with rename detection across the
    # pre-/post-layout prefixes. A whole-repo move diff includes SQL/markdown
    # `---` lines that panic cargo-mutants' patch parser; path-filtering only
    # the new prefix also breaks rename detection and looks like full-file adds.
    #
    # Module splits (`foo.rs` → `foo/*.rs`) are 1→N moves: default `-M` cannot
    # rename one source onto many destinations, so every new file looks like a
    # full add and cargo-mutants re-tests the entire moved surface (OOM / SIGTERM
    # on large splits). When we detect that pattern, lower the copy threshold and
    # enable `--find-copies-harder` so shared lines are context; only true edits
    # stay as `+` hunks. Unrelated PRs keep plain `-M` (unchanged sensitivity).
    local diff_file out_dir diff_paths diff_opts
    diff_file="$(mktemp)"
    diff_paths=("crates/${pkg}/" "backend/crates/${pkg}/")
    diff_opts=(-M)
    local deleted_rs split_stem
    while IFS= read -r deleted_rs; do
      [[ -n "$deleted_rs" ]] || continue
      split_stem="${deleted_rs%.rs}"
      if git diff --diff-filter=A --name-only "${base}...${head_ref}" -- \
          "${diff_paths[@]}" 2>/dev/null \
          | grep -F "${split_stem}/" | grep -q '\.rs$'; then
        diff_opts=(-M05 -C05 --find-copies-harder)
        log "diff: module-split detected for ${deleted_rs}; using copy-aware -M05 -C05"
        break
      fi
    done < <(git diff --diff-filter=D --name-only "${base}...${head_ref}" -- \
      "${diff_paths[@]}" 2>/dev/null | grep -E '\.rs$' || true)
    git diff "${diff_opts[@]}" "${base}...${head_ref}" -- \
      "${diff_paths[@]}" >"$diff_file" || true
    if [[ ! -s "$diff_file" ]]; then
      log "diff: skip $pkg (no package path changes)"
      rm -f "$diff_file"
      continue
    fi
    # Pure R100 renames produce rename headers but no @@ hunks — nothing to mutate.
    if ! grep -qE '^@@ ' "$diff_file"; then
      log "diff: skip $pkg (rename-only; no content hunks)"
      rm -f "$diff_file"
      continue
    fi
    # Only care about Rust content hunks. Test-only edits are excluded by
    # .cargo/mutants.toml (`**/tests/**/*.rs`) and cannot yield mutants.
    if ! grep -E '^\+\+\+ b/.*\.rs' "$diff_file" | grep -qv '/tests/'; then
      if grep -E '^\+\+\+ b/.*\.rs' "$diff_file" | grep -q '/tests/'; then
        log "diff: skip $pkg (only test .rs hunks; excluded from mutants)"
      else
        log "diff: skip $pkg (no .rs content hunks)"
      fi
      rm -f "$diff_file"
      continue
    fi

    any=1
    out_dir="$output/$pkg"
    mkdir -p "$out_dir"
    log "diff run: $pkg"
    set +e
    cargo mutants \
      -p "$pkg" \
      -j "$JOBS" \
      --no-shuffle \
      --in-diff "$diff_file" \
      --output "$out_dir" \
      2>&1 | tee "$out_dir/run.log"
    local rc=${PIPESTATUS[0]}
    set -e
    rm -f "$diff_file"

    local outcomes="$out_dir/mutants.out/outcomes.json"
    if [[ ! -f "$outcomes" ]]; then
      # No mutants in the touched region. Match only exact zero-count / empty-filter
      # phrases — never a bare "0 mutants" substring (hits "10 mutants", "100 mutants").
      if grep -qE 'Found 0 mutants( to test)?([[:space:]]|$)' "$out_dir/run.log" 2>/dev/null \
        || grep -qF 'No mutants to filter' "$out_dir/run.log" 2>/dev/null; then
        log "diff: $pkg produced 0 mutants in changed lines"
        continue
      fi
      log "diff: $pkg missing outcomes (rc=$rc); treating as failure"
      failed=1
      continue
    fi

    local missed timeout caught
    missed="$(jq -r '.missed // 0' "$outcomes")"
    timeout="$(jq -r '.timeout // 0' "$outcomes")"
    caught="$(jq -r '.caught // 0' "$outcomes")"
    log "diff: $pkg missed=$missed timeout=$timeout (rc=$rc)"
    if [[ "$missed" -gt 0 || "$timeout" -gt 0 ]]; then
      if [[ -f "$out_dir/mutants.out/missed.txt" ]]; then
        log "missed mutants:"
        cat "$out_dir/mutants.out/missed.txt" >&2 || true
      fi
      record_mutants_pkg "$pkg" "$caught" "$missed" "$timeout" "fail"
      failed=1
    else
      record_mutants_pkg "$pkg" "$caught" "$missed" "$timeout" "pass"
    fi
  done

  if [[ "$any" -eq 0 ]]; then
    log "diff: no critical package sources changed"
    write_mutants_fragment "pass" "no critical package sources changed in diff"
    exit 0
  fi
  if [[ "$failed" -ne 0 ]]; then
    write_mutants_fragment "fail" "diff mode: new missed/timeout mutants in critical crates"
    die "diff mode: new missed/timeout mutants in critical crates"
  fi
  write_mutants_fragment "pass" "diff mutation run ok (caught mutants in changed lines)"
  log "diff mutation run ok"
}

cmd_threshold() {
  local outcomes=""
  local package=""
  local output="$OUTPUT_ROOT"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --outcomes) outcomes="$2"; shift 2 ;;
      --package) package="$2"; shift 2 ;;
      --output) output="$2"; shift 2 ;;
      -h|--help) usage; exit 0 ;;
      *) die "unknown threshold option: $1" ;;
    esac
  done
  require_cmd jq
  if [[ -n "$outcomes" ]]; then
    [[ -n "$package" ]] || die "--package required with --outcomes"
    check_threshold "$package" "$outcomes" || die "threshold check failed for $package"
    exit 0
  fi
  critical_packages
  local pkg failed=0
  for pkg in "${CRITICAL_PACKAGES[@]}"; do
    local path="$output/aggregate/${pkg}.outcomes.json"
    if [[ ! -f "$path" ]]; then
      path="$output/$pkg/mutants.out/outcomes.json"
    fi
    if ! check_threshold "$pkg" "$path"; then
      failed=1
    fi
  done
  [[ "$failed" -eq 0 ]] || die "threshold check failed"
  log "threshold check ok"
}

main() {
  local cmd="${1:-}"
  shift || true
  case "$cmd" in
    install) cmd_install "$@" ;;
    full) cmd_full "$@" ;;
    diff) cmd_diff "$@" ;;
    threshold) cmd_threshold "$@" ;;
    -h|--help|help|"") usage; [[ -n "$cmd" ]] || exit 1; exit 0 ;;
    *) die "unknown mode: $cmd (expected diff|full|threshold|install)" ;;
  esac
}

main "$@"
