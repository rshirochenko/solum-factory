#!/usr/bin/env bash
# SMT routing-config satisfiability gate (Z3 + pure Rust).
# Shell + Rust + Z3 binary only. No Node. No Python.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

Z3_VERSION="${Z3_VERSION:-4.13.4}"
Z3_DIR="${Z3_DIR:-${HOME}/.cache/solum-z3/${Z3_VERSION}}"
# Ubuntu x86_64 glibc binary from the Z3 GitHub release.
Z3_ASSET="${Z3_ASSET:-z3-${Z3_VERSION}-x64-glibc-2.35}"
Z3_URL="${Z3_URL:-https://github.com/Z3Prover/z3/releases/download/z3-${Z3_VERSION}/${Z3_ASSET}.zip}"
# sha256 of the zip (pin bumps deliberately with factory.yaml).
Z3_ZIP_SHA256="${Z3_ZIP_SHA256:-93f91f9c6f4a00a041c19fc7a74adc1f441c8244ce70d486e19abcd89c6a014b}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

ensure_z3() {
  if command -v z3 >/dev/null 2>&1; then
    echo "z3: $(command -v z3) ($(z3 --version | head -n1))"
    return 0
  fi
  local bin="${Z3_DIR}/bin/z3"
  if [[ -x "$bin" ]]; then
    export PATH="${Z3_DIR}/bin:${PATH}"
    echo "z3: cached ${bin} ($(z3 --version | head -n1))"
    return 0
  fi
  echo "Installing pinned Z3 ${Z3_VERSION} → ${Z3_DIR}"
  mkdir -p "$Z3_DIR"
  local zip="${work}/z3.zip"
  curl -fsSL "$Z3_URL" -o "$zip"
  local got
  got="$(sha256sum "$zip" | awk '{print $1}')"
  if [[ "$got" != "$Z3_ZIP_SHA256" ]]; then
    echo "Z3 zip sha256 mismatch: expected ${Z3_ZIP_SHA256}, got ${got}" >&2
    exit 1
  fi
  unzip -q "$zip" -d "$work"
  # Archive root is the asset name.
  rm -rf "${Z3_DIR}"
  mv "${work}/${Z3_ASSET}" "${Z3_DIR}"
  export PATH="${Z3_DIR}/bin:${PATH}"
  z3 --version
}

echo "==> Rust catalog satisfiability"
cargo run -q -p router-core --bin smt_routing_check -- check-rust

echo "==> Emit SMT-LIB2 (sat catalog)"
cargo run -q -p router-core --bin smt_routing_check -- emit-sat >"${work}/routing.smt2"
cargo run -q -p router-core --bin smt_routing_check -- emit-unsat >"${work}/unsat.smt2"

ensure_z3

echo "==> Z3 check-sat on StaticCatalog encoding (expect sat)"
sat_out="$(z3 -smt2 "${work}/routing.smt2" | tr -d '\r')"
echo "z3(routing): ${sat_out}"
if [[ "$sat_out" != "sat" ]]; then
  echo "SMT routing check failed: expected sat, got: ${sat_out}" >&2
  exit 1
fi

echo "==> Z3 negative fixture (expect unsat)"
unsat_out="$(z3 -smt2 "${work}/unsat.smt2" | tr -d '\r')"
echo "z3(unsat-fixture): ${unsat_out}"
if [[ "$unsat_out" != "unsat" ]]; then
  echo "SMT negative fixture failed: expected unsat, got: ${unsat_out}" >&2
  exit 1
fi

echo "SMT routing-config check OK"
