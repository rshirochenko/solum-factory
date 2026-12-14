#!/usr/bin/env bash
# Build Lean 4 proofs under proofs/lean, reject `sorry`, audit `#print axioms`.
# Shell + elan/lake only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

PROOFS_DIR="$FACTORY_ROOT/proofs/lean"
TOOLCHAIN_FILE="$PROOFS_DIR/lean-toolchain"

write_lean_fragment() {
  local status="$1"
  local sorry_count="${2:-0}"
  local build_secs="${3:-0}"
  proof_fragment_enabled || return 0
  local theorems theorem_count toolchain
  toolchain="$(tr -d '[:space:]' < "$TOOLCHAIN_FILE" 2>/dev/null || true)"
  mapfile -t theorems < <(
    grep -RIhE --include='*.lean' '^[[:space:]]*theorem[[:space:]]+' "$PROOFS_DIR" \
      | grep -v '/\.lake/' \
      | sed -E 's/^[[:space:]]*theorem[[:space:]]+([^[:space:]:({]+).*/\1/' \
      | grep -v '^Buggy\.' \
      | sort -u || true
  )
  theorem_count="${#theorems[@]}"
  local theorems_json
  if [[ "$theorem_count" -eq 0 ]]; then
    theorems_json='[]'
  else
    theorems_json="$(printf '%s\n' "${theorems[@]}" | jq -R . | jq -s .)"
  fi
  local body
  body="$(jq -n \
    --arg status "$status" \
    --arg rerun "./factory/scripts/lean_check.sh" \
    --arg version "$toolchain" \
    --argjson theorem_count "$theorem_count" \
    --argjson sorry_count "$sorry_count" \
    --argjson build_secs "$build_secs" \
    --argjson theorems "$theorems_json" \
    '{
      status: $status,
      summary: (if $status == "pass" then
        ("lake build ok; theorems=" + ($theorem_count|tostring) + "; sorry=0")
      else
        "Lean verification failed"
      end),
      rerun: $rerun,
      tool: {name: "lean4", version: $version},
      details: {
        theorem_count: $theorem_count,
        sorry_count: $sorry_count,
        build_secs: $build_secs,
        theorems: $theorems
      },
      artifact_hashes: {}
    }')"
  write_proof_fragment "lean" "$body"
}

if [[ ! -f "$TOOLCHAIN_FILE" ]]; then
  echo "lean_check: missing $TOOLCHAIN_FILE" >&2
  write_lean_fragment "fail" 0 0
  exit 1
fi

TOOLCHAIN="$(tr -d '[:space:]' < "$TOOLCHAIN_FILE")"
echo "lean_check: toolchain $TOOLCHAIN"

# Install elan if needed (non-interactive).
if ! command -v elan >/dev/null 2>&1 && [[ ! -x "${HOME}/.elan/bin/elan" ]]; then
  echo "lean_check: installing elan"
  curl https://raw.githubusercontent.com/leanprover/elan/master/elan-init.sh -sSf |
    sh -s -- -y --default-toolchain none
fi
# shellcheck disable=SC1091
source "${HOME}/.elan/env"

# Pin / ensure the project toolchain is present.
elan toolchain install "$TOOLCHAIN"
elan override set --path "$PROOFS_DIR" "$TOOLCHAIN" >/dev/null 2>&1 || true

cd "$PROOFS_DIR"

echo "lean_check: scanning for sorry / admit"
SORRY_HITS="$(grep -RInE --include='*.lean' '(^|[^A-Za-z0-9_])(sorry|admit)([^A-Za-z0-9_]|$)' . \
  | grep -v '/\.lake/' || true)"
if [[ -n "$SORRY_HITS" ]]; then
  echo "$SORRY_HITS"
  echo "lean_check: FAIL — sorry/admit found in proofs" >&2
  local_sorry_count="$(printf '%s\n' "$SORRY_HITS" | grep -c . || true)"
  write_lean_fragment "fail" "${local_sorry_count:-1}" 0
  exit 1
fi
echo "lean_check: no sorry/admit"

echo "lean_check: lake build"
START="$(date +%s)"
set +e
lake build
LAKE_RC=$?
set -e
BUILD_SECS=$(( $(date +%s) - START ))
if [[ "$LAKE_RC" -ne 0 ]]; then
  echo "lean_check: FAIL — lake build" >&2
  write_lean_fragment "fail" 0 "$BUILD_SECS"
  exit 1
fi
echo "lean_check: lake build ok (${BUILD_SECS}s)"

echo "lean_check: axiom audit (#print axioms)"
AXIOM_OUT="$(mktemp)"
# Allowed: Lean's standard axioms + native_decide trust base.
# (propext / Quot.sound / Classical.choice; ofReduceBool / trustCompiler from native_decide)
ALLOWED_REGEX='^(propext|Quot\.sound|Classical\.choice|Lean\.ofReduceBool|Lean\.trustCompiler)$'
set +e
lake env lean Router/AxiomAudit.lean >"$AXIOM_OUT" 2>&1
AX_RC=$?
set -e
if [[ "$AX_RC" -ne 0 ]]; then
  echo "lean_check: FAIL — AxiomAudit.lean did not elaborate" >&2
  cat "$AXIOM_OUT" >&2
  rm -f "$AXIOM_OUT"
  write_lean_fragment "fail" 0 "$BUILD_SECS"
  exit 1
fi

# Each `#print axioms T` prints `T depends on axioms: [...]` or `T does not depend on any axioms`
bad=0
while IFS= read -r line; do
  case "$line" in
    *"does not depend on any axioms"*) continue ;;
    *"depends on axioms:"*)
      axioms="${line#*depends on axioms:}"
      axioms="${axioms#"${axioms%%[![:space:]]*}"}"  # ltrim
      axioms="${axioms#[}"
      axioms="${axioms%]}"
      IFS=',' read -r -a parts <<<"$axioms"
      for ax in "${parts[@]}"; do
        ax="$(echo "$ax" | tr -d '[:space:]')"
        [[ -z "$ax" ]] && continue
        if ! echo "$ax" | grep -Eq "$ALLOWED_REGEX"; then
          echo "lean_check: non-standard axiom: $ax  (from: $line)" >&2
          bad=1
        fi
      done
      ;;
  esac
done <"$AXIOM_OUT"

if [[ "$bad" -ne 0 ]]; then
  echo "lean_check: FAIL — non-standard axioms present" >&2
  rm -f "$AXIOM_OUT"
  write_lean_fragment "fail" 0 "$BUILD_SECS"
  exit 1
fi
rm -f "$AXIOM_OUT"
echo "lean_check: axioms ok (only Lean standard / none)"

write_lean_fragment "pass" 0 "$BUILD_SECS"
echo "lean_check: PASS (build ${BUILD_SECS}s)"
