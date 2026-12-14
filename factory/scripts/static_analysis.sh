#!/usr/bin/env bash
# Static analysis gate orchestrator: clippy (strict), ast-grep, crate DAG, cargo-machete.
# Zero Node. Installs pinned Rust tooling via cargo-binstall when missing.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

AST_GREP_VERSION="${AST_GREP_VERSION:-0.39.7}"
CARGO_MACHETE_VERSION="${CARGO_MACHETE_VERSION:-0.9.1}"
# Keep in sync with factory.yaml → x-pstack.staticAnalysis.tools

usage() {
  cat <<'EOF'
Usage: factory/scripts/static_analysis.sh [all|clippy|ast-grep|dag|machete]
EOF
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1
}

ensure_binstall() {
  if need_cmd cargo-binstall; then
    return 0
  fi
  echo "static_analysis: installing cargo-binstall"
  curl -L --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash
  export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
}

ensure_ast_grep() {
  if need_cmd ast-grep && ast-grep --version 2>/dev/null | grep -q "$AST_GREP_VERSION"; then
    return 0
  fi
  ensure_binstall
  echo "static_analysis: installing ast-grep@${AST_GREP_VERSION} (Rust binary)"
  cargo binstall -y --force "ast-grep@${AST_GREP_VERSION}"
}

ensure_machete() {
  if need_cmd cargo-machete; then
    return 0
  fi
  ensure_binstall
  echo "static_analysis: installing cargo-machete@${CARGO_MACHETE_VERSION}"
  cargo binstall -y --force "cargo-machete@${CARGO_MACHETE_VERSION}"
}

run_clippy() {
  echo "=== clippy (workspace lints + clippy.toml) ==="
  # Lib/bin targets only: unwrap/expect/panic are allowed in tests via clippy.toml
  # when unit tests are compiled; integration tests stay under `cargo test`.
  cargo clippy --workspace --locked -- -D warnings
}

run_ast_grep() {
  echo "=== ast-grep scan ==="
  ensure_ast_grep
  ast-grep scan --error
}

run_dag() {
  echo "=== crate dependency DAG ==="
  bash "$FACTORY_ROOT/scripts/check_crate_dag.sh"
}

run_machete() {
  echo "=== cargo-machete (unused deps) ==="
  ensure_machete
  cargo machete
}

cmd="${1:-all}"
case "$cmd" in
  -h|--help) usage; exit 0 ;;
  all)
    run_clippy
    run_ast_grep
    run_dag
    run_machete
    echo "static_analysis: all gates ok"
    ;;
  clippy) run_clippy ;;
  ast-grep|sg) run_ast_grep ;;
  dag) run_dag ;;
  machete|unused-deps) run_machete ;;
  *)
    usage >&2
    exit 2
    ;;
esac
