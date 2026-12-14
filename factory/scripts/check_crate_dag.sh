#!/usr/bin/env bash
# Crate dependency DAG / import-boundary gate.
# - backend/ must not depend on factory/ (Cargo path deps or source includes)
# - core crates must not pull IO crates (reqwest/sqlx/axum/hyper/…)
# Zero Node. Bash + python3 stdlib only.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

export CORE_CRATES='router-core
router-classifier
router-hmm
router-config
router-translate'

export FORBIDDEN_IO_DEPS='reqwest
sqlx
axum
hyper
hyper-util
tower-http
tokio-postgres
postgres
mysql
mysql_async
redis
lettre
tungstenite
tokio-tungstenite'

fail=0

echo "check_crate_dag: scanning backend → factory boundaries"

while IFS= read -r -d '' toml; do
  if grep -nE 'path\s*=\s*"[^"]*factory[^"]*"' "$toml" >/dev/null 2>&1; then
    echo "error: Cargo path dependency into factory/ in $toml:" >&2
    grep -nE 'path\s*=\s*"[^"]*factory[^"]*"' "$toml" >&2 || true
    fail=1
  fi
done < <(find backend/crates -name Cargo.toml -print0)

matches="$(
  grep -RInE \
    --include='*.rs' \
    -e 'include_(str|bytes)!\s*\(\s*"([^"]*factory/[^"]*)"' \
    -e "include_(str|bytes)!\s*\(\s*'([^']*factory/[^']*)'" \
    backend/crates 2>/dev/null || true
)"
if [[ -n "$matches" ]]; then
  echo "error: backend source includes factory/ paths:" >&2
  echo "$matches" >&2
  fail=1
fi

matches="$(
  grep -RInE --include='*.rs' -e '\bfactory::' backend/crates 2>/dev/null || true
)"
if [[ -n "$matches" ]]; then
  echo "error: backend references factory:: path:" >&2
  echo "$matches" >&2
  fail=1
fi

echo "check_crate_dag: scanning core crates for IO dependencies"

python3 - <<'PY' || fail=1
import os
import re
import sys
from pathlib import Path

core = [c for c in os.environ["CORE_CRATES"].splitlines() if c.strip()]
forbidden = {c for c in os.environ["FORBIDDEN_IO_DEPS"].splitlines() if c.strip()}
# tokio features that imply host IO / networking in core domain crates
forbidden_tokio = {"net", "fs", "process", "signal"}
errors = []

def deps_and_tokio_features(toml_path: Path):
    text = toml_path.read_text(encoding="utf-8")
    section = None
    names = []
    tokio_features = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].rstrip()
        if not line.strip():
            continue
        if line.startswith("["):
            section = line.strip()
            continue
        if section != "[dependencies]":
            continue
        key = line.split("=", 1)[0].strip().strip('"')
        if key:
            names.append(key)
        if key == "tokio":
            m = re.search(r"features\s*=\s*\[([^\]]*)\]", line)
            if m:
                tokio_features = re.findall(r'"([^"]+)"', m.group(1))
            elif "{" in line and "}" not in line:
                # multi-line table — rare; scan following lines handled loosely
                pass
    # multi-line tokio = { ... }
    if "tokio" in names and not tokio_features:
        m = re.search(
            r"(?m)^\s*tokio\s*=\s*\{([^}]*)\}",
            "\n".join(
                l.split("#", 1)[0]
                for l in text.splitlines()
            ),
        )
        # Better: extract from [dependencies] block only
        dep_block = []
        section = None
        for raw in text.splitlines():
            line = raw.split("#", 1)[0]
            if line.startswith("["):
                section = line.strip()
                continue
            if section == "[dependencies]":
                dep_block.append(line)
        block = "\n".join(dep_block)
        m = re.search(r"tokio\s*=\s*\{([^}]*)\}", block, re.S)
        if m:
            tokio_features = re.findall(r'"([^"]+)"', m.group(1))
    return names, tokio_features

for crate in core:
    toml = Path("backend/crates") / crate / "Cargo.toml"
    if not toml.is_file():
        errors.append(f"missing core crate manifest {toml}")
        continue
    names, tokio_features = deps_and_tokio_features(toml)
    for bad in sorted(forbidden.intersection(names)):
        errors.append(f"core crate {crate} depends on IO crate '{bad}' ({toml})")
    for feat in tokio_features:
        if feat in forbidden_tokio:
            errors.append(
                f"core crate {crate} enables tokio feature '{feat}' (IO) in {toml}"
            )

# Workspace members must live under backend/crates/
ws = Path("Cargo.toml").read_text(encoding="utf-8")
m = re.search(r"(?m)^members\s*=\s*\[(.*?)\]", ws, re.S)
if not m:
    errors.append("workspace members list not found in Cargo.toml")
else:
    for member in re.findall(r'"([^"]+)"', m.group(1)):
        if not member.startswith("backend/crates/"):
            errors.append(f"workspace member '{member}' is outside backend/crates/")

if errors:
    for e in errors:
        print(f"error: {e}", file=sys.stderr)
    sys.exit(1)
print("check_crate_dag: core + members ok")
PY
py_rc=$?
if [[ "$py_rc" -ne 0 ]]; then
  fail=1
fi

if [[ "$fail" -ne 0 ]]; then
  echo "check_crate_dag: FAILED" >&2
  exit 1
fi

echo "check_crate_dag: ok"
