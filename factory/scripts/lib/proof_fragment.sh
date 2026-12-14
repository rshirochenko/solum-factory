#!/usr/bin/env bash
# Shared helpers for writing machine-readable proof fragments.
# Sourced by verification scripts when PROOF_FRAGMENT_DIR is set.
# Shell + jq only. No Node. No Python.
#
# Fragment schema (JSON object):
#   gate, status (pass|fail|skipped), commit, tool{name,version,sha256?},
#   rerun, summary, details (gate-specific), artifact_hashes{path:sha256}

proof_fragment_enabled() {
  [[ -n "${PROOF_FRAGMENT_DIR:-}" ]]
}

proof_fragment_commit() {
  if [[ -n "${PROOF_COMMIT:-}" ]]; then
    printf '%s' "$PROOF_COMMIT"
    return
  fi
  git rev-parse HEAD 2>/dev/null || printf 'unknown'
}

proof_fragment_init_dir() {
  proof_fragment_enabled || return 0
  mkdir -p "$PROOF_FRAGMENT_DIR"
}

# write_proof_fragment <gate> <json-object-without-gate>
# Merges gate + commit into the object and writes $PROOF_FRAGMENT_DIR/<gate>.json
write_proof_fragment() {
  local gate="$1"
  local body="$2"
  proof_fragment_enabled || return 0
  proof_fragment_init_dir
  local commit
  commit="$(proof_fragment_commit)"
  local out="$PROOF_FRAGMENT_DIR/${gate}.json"
  jq -n \
    --arg gate "$gate" \
    --arg commit "$commit" \
    --argjson body "$body" \
    '$body + {gate: $gate, commit: $commit}' >"$out"
}

# sha256 of a file if it exists; empty otherwise
proof_sha256() {
  local path="$1"
  if [[ -f "$path" ]]; then
    sha256sum "$path" | awk '{print $1}'
  fi
}

write_skipped_fragment() {
  local gate="$1"
  local reason="$2"
  local rerun="${3:-}"
  local tool_name="${4:-}"
  local tool_version="${5:-}"
  proof_fragment_enabled || return 0
  local body
  body="$(jq -n \
    --arg status "skipped" \
    --arg reason "$reason" \
    --arg rerun "$rerun" \
    --arg tool_name "$tool_name" \
    --arg tool_version "$tool_version" \
    '{
      status: $status,
      summary: $reason,
      rerun: $rerun,
      tool: (if $tool_name == "" then null else {name: $tool_name, version: $tool_version} end),
      details: {reason: $reason},
      artifact_hashes: {}
    }')"
  write_proof_fragment "$gate" "$body"
}
