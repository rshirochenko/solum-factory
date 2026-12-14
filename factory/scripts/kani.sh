#!/usr/bin/env bash
# Run all Solum Kani harnesses with the pinned verifier.
# Shell + Rust only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

KANI_VERSION="${KANI_VERSION:-0.68.0}"

ensure_kani() {
  if command -v cargo-kani >/dev/null 2>&1; then
    local got
    got="$(cargo kani --version 2>/dev/null | head -n1 || true)"
    if [[ "$got" == *"$KANI_VERSION"* ]]; then
      return 0
    fi
    echo "kani.sh: found '$got' but want $KANI_VERSION; reinstalling" >&2
  else
    echo "kani.sh: cargo-kani not found; installing kani-verifier $KANI_VERSION" >&2
  fi
  cargo install --locked kani-verifier --version "$KANI_VERSION"
  cargo kani setup
}

ensure_kani

# Per-crate packages that host #[cfg(kani)] proofs. Keep this list aligned with
# factory/skills/kani-verify/SKILL.md coverage table.
PACKAGES=(
  router-core
  router-auth
  router-sse
  router-serving
  router-hmm
  router-classifier
  router-telemetry
)

echo "kani.sh: running Kani $KANI_VERSION on ${#PACKAGES[@]} packages"
START="$(date +%s)"

for pkg in "${PACKAGES[@]}"; do
  echo "kani.sh: === $pkg ==="
  # -Z function-contracts: unstable #[kani::requires]/ensures]/proof_for_contract
  # --default-unwind 32: safety net; individual harnesses set #[kani::unwind]
  cargo kani -p "$pkg" \
    -Z function-contracts \
    --default-unwind 32
done

END="$(date +%s)"
ELAPSED=$((END - START))
echo "kani.sh: all harnesses passed in ${ELAPSED}s"
if [[ "$ELAPSED" -gt 600 ]]; then
  echo "kani.sh: WARNING — exceeded ~10 min CI budget (${ELAPSED}s)" >&2
fi
