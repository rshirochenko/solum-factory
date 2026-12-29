#!/usr/bin/env bash
# Run all Solum Kani harnesses with the pinned verifier.
# Shell + Rust only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

KANI_VERSION="${KANI_VERSION:-0.68.0}"

list_kani_harnesses() {
  # Emit "package\tname" for each #[kani::proof] / proof_for_contract harness.
  local pkg crate f
  for pkg in "${PACKAGES[@]}"; do
    crate="$ROOT/backend/crates/$pkg"
    [[ -d "$crate" ]] || continue
    while IFS= read -r f; do
      # Match the fn name on the line after #[kani::proof...] attributes.
      awk -v pkg="$pkg" '
        /#\[kani::proof/ { want=1; next }
        want && /^[[:space:]]*fn[[:space:]]+/ {
          name=$0
          sub(/^[[:space:]]*fn[[:space:]]+/, "", name)
          sub(/[[:space:]]*\(.*$/, "", name)
          print pkg "\t" name
          want=0
        }
        /^[[:space:]]*#\[/ { next }
        /^[[:space:]]*$/ { next }
        { if (want && !/^[[:space:]]*#\[/) want=0 }
      ' "$f"
    done < <(find "$crate" -name '*.rs' -print)
  done
}

write_kani_fragment() {
  local status="$1"
  proof_fragment_enabled || return 0
  local harnesses_json
  harnesses_json="$(
    list_kani_harnesses | jq -R -s -c --arg status "$status" '
      split("\n")
      | map(select(length > 0))
      | map(split("\t"))
      | map({package: .[0], name: .[1], result: $status})
    '
  )"
  local body
  body="$(jq -n \
    --arg status "$status" \
    --arg rerun "./factory/scripts/kani.sh" \
    --arg version "$KANI_VERSION" \
    --argjson harnesses "$harnesses_json" \
    '{
      status: $status,
      summary: (if $status == "pass" then
        ("all Kani harnesses passed (" + ($harnesses|length|tostring) + ")")
      else
        "one or more Kani harnesses failed"
      end),
      rerun: $rerun,
      tool: {name: "kani-verifier", version: $version},
      details: {harnesses: $harnesses},
      artifact_hashes: {}
    }')"
  write_proof_fragment "kani" "$body"
}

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
  cargo install --locked --force kani-verifier --version "$KANI_VERSION"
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
KANI_FAILED=0

for pkg in "${PACKAGES[@]}"; do
  echo "kani.sh: === $pkg ==="
  # -Z function-contracts: unstable #[kani::requires]/ensures]/proof_for_contract
  # --default-unwind 32: safety net; individual harnesses set #[kani::unwind]
  set +e
  cargo kani -p "$pkg" \
    -Z function-contracts \
    --default-unwind 32
  rc=$?
  set -e
  if [[ "$rc" -ne 0 ]]; then
    KANI_FAILED=1
  fi
done

END="$(date +%s)"
ELAPSED=$((END - START))
if [[ "$KANI_FAILED" -ne 0 ]]; then
  write_kani_fragment "fail"
  echo "kani.sh: one or more packages failed (${ELAPSED}s)" >&2
  exit 1
fi
write_kani_fragment "pass"
echo "kani.sh: all harnesses passed in ${ELAPSED}s"
if [[ "$ELAPSED" -gt 600 ]]; then
  echo "kani.sh: WARNING — exceeded ~10 min CI budget (${ELAPSED}s)" >&2
fi
