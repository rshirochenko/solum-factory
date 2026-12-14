#!/usr/bin/env bash
# Build Lean 4 proofs under proofs/lean, reject `sorry`, audit `#print axioms`.
# Shell + elan/lake only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

PROOFS_DIR="$FACTORY_ROOT/proofs/lean"
TOOLCHAIN_FILE="$PROOFS_DIR/lean-toolchain"

if [[ ! -f "$TOOLCHAIN_FILE" ]]; then
  echo "lean_check: missing $TOOLCHAIN_FILE" >&2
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
if grep -RInE --include='*.lean' '(^|[^A-Za-z0-9_])(sorry|admit)([^A-Za-z0-9_]|$)' . \
  | grep -v '/\.lake/' ; then
  echo "lean_check: FAIL — sorry/admit found in proofs" >&2
  exit 1
fi
echo "lean_check: no sorry/admit"

echo "lean_check: lake build"
START="$(date +%s)"
lake build
BUILD_SECS=$(( $(date +%s) - START ))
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
  exit 1
fi
rm -f "$AXIOM_OUT"
echo "lean_check: axioms ok (only Lean standard / none)"

echo "lean_check: PASS (build ${BUILD_SECS}s)"
