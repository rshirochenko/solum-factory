#!/usr/bin/env python3
"""Empty-queue seed planner for the issue auto-resolver.

When a resolver sweep finds 0 eligible issues, seed work instead of exiting.
This module is stdlib-only (no network). It plans seed actions from a JSON
snapshot the resolver (or offline tests) supplies.

Priority (otherwise chain, capped at x-pstack.implementParallelism):
  (a) upstream-sync — file the next unported weave-os/router feature(s)
  (b) foreman-refactor — one self-directed refactor/hardening issue
  (c) promote-log-error — oldest severity=error log-error after dedupe

Never re-promote expected log noise (see EXPECTED_NOISE_* and docs/QUEUE_SEED.md).

Exit codes:
  0 — plan produced (including "no seed needed")
  1 — error
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]

# Ordered fallback path — validate_factory asserts this is non-empty and matches.
FALLBACK_PATH: list[str] = [
    "upstream-sync",
    "foreman-refactor",
    "promote-log-error",
]

DEFAULT_MAX_SEED = 5

# Probe / noise routes that must never re-enter the auto queue.
PROBE_404_ROUTES: frozenset[str] = frozenset(
    {
        "/v1/models",
        "/models",
        "/api/v1/models",
        "/health",
        "/v1/health",
        "/favicon.ico",
    }
)

CHAT_ROUTE_RE = re.compile(r"^/v\d+/chat(/completions)?/?$")
FINGERPRINT_RE = re.compile(
    r"(?im)^\s*fingerprint:\s*([0-9a-f]{8,})\s*$"
)
SEVERITY_RE = re.compile(r"(?im)^\s*[-*]?\s*severity:\s*(\w+)\s*$")
ROUTE_RE = re.compile(
    r'(?i)"route"\s*:\s*"([^"]+)"|^\s*[-*]?\s*route:\s*(\S+)',
    re.M,
)
EVENT_RE = re.compile(r'(?i)"event"\s*:\s*"([^"]+)"')
STATUS_RE = re.compile(r'(?i)"status"\s*:\s*(\d{3})')
LEVEL_RE = re.compile(r'(?i)"level"\s*:\s*"([^"]+)"')
METHOD_RE = re.compile(
    r"(?i)\b(GET|OPTIONS|HEAD|POST|PUT|PATCH|DELETE)\b"
)


def _labels(issue: dict[str, Any]) -> set[str]:
    raw = issue.get("labels") or []
    out: set[str] = set()
    for item in raw:
        if isinstance(item, str):
            out.add(item)
        elif isinstance(item, dict) and item.get("name"):
            out.add(str(item["name"]))
    return out


def fingerprint_of(issue: dict[str, Any]) -> str | None:
    explicit = issue.get("fingerprint")
    if isinstance(explicit, str) and explicit.strip():
        return explicit.strip().lower()
    body = issue.get("body") or ""
    match = FINGERPRINT_RE.search(body)
    if match:
        return match.group(1).lower()
    return None


def severity_of(issue: dict[str, Any]) -> str | None:
    labels = _labels(issue)
    if "error" in labels and "warning" not in labels:
        return "error"
    if "warning" in labels and "error" not in labels:
        return "warning"
    explicit = issue.get("severity")
    if isinstance(explicit, str) and explicit.strip():
        return explicit.strip().lower()
    body = issue.get("body") or ""
    match = SEVERITY_RE.search(body)
    if match:
        return match.group(1).lower()
    level = LEVEL_RE.search(body)
    if level:
        return level.group(1).lower()
    return None


def _route_of(issue: dict[str, Any]) -> str | None:
    body = issue.get("body") or ""
    title = issue.get("title") or ""
    blob = f"{title}\n{body}"
    match = ROUTE_RE.search(blob)
    if not match:
        return None
    return (match.group(1) or match.group(2) or "").rstrip("/") or "/"


def _event_of(issue: dict[str, Any]) -> str | None:
    body = issue.get("body") or ""
    match = EVENT_RE.search(body)
    return match.group(1) if match else None


def _status_of(issue: dict[str, Any]) -> int | None:
    body = issue.get("body") or ""
    match = STATUS_RE.search(body)
    if not match:
        return None
    try:
        return int(match.group(1))
    except ValueError:
        return None


def _methods_of(issue: dict[str, Any]) -> set[str]:
    blob = f"{issue.get('title') or ''}\n{issue.get('body') or ''}"
    return {m.upper() for m in METHOD_RE.findall(blob)}


def is_expected_noise(issue: dict[str, Any]) -> bool:
    """Return True when the issue is expected log noise and must stay no-auto."""
    event = (_event_of(issue) or "").lower()
    status = _status_of(issue)
    route = _route_of(issue) or ""
    route_norm = route if route.startswith("/") else f"/{route}"
    # Collapse templated /v<n>/… forms seen in titles.
    route_norm = re.sub(r"/v<\w+>/", "/v1/", route_norm)
    route_norm = re.sub(r"/v\d+/", "/v1/", route_norm)
    methods = _methods_of(issue)
    body = (issue.get("body") or "").lower()
    title = (issue.get("title") or "").lower()
    blob = f"{title}\n{body}"

    # 401 auth_reject (missing/invalid key probes).
    if event == "auth_reject" and (status in (None, 401) or "401" in blob):
        return True
    if "auth_reject" in blob and ("401" in blob or '"status":401' in blob.replace(" ", "")):
        return True

    # 403 Cloudflare Access on / and /ui.
    if event in {"access_reject", "cf_access_reject"} and (
        status in (None, 403) or "403" in blob
    ):
        if route_norm in {"/", "/ui"} or route_norm.startswith("/ui/"):
            return True
    if "access_reject" in blob and "403" in blob and (
        '"route":"/"' in blob.replace(" ", "")
        or '"route":"/ui"' in blob.replace(" ", "")
        or re.search(r"(?m)^\s*[-*]?\s*route:\s*/(?:ui)?\s*$", blob)
    ):
        return True

    # 404 probe / unknown routes.
    if status in (None, 404) and (
        event in {"not_found", "404"} or "not_found" in blob or "404" in blob
    ):
        if route_norm in PROBE_404_ROUTES:
            return True
        # GET/OPTIONS (and HEAD) on the chat completions route — bots/probes.
        if CHAT_ROUTE_RE.match(route_norm) and methods.intersection(
            {"GET", "OPTIONS", "HEAD"}
        ):
            return True
        if CHAT_ROUTE_RE.match(route_norm) and "get" in blob and "404" in blob:
            return True

    # 503 provider_misconfigured with no provider key configured.
    if event == "provider_misconfigured" and (
        status in (None, 503) or "503" in blob
    ):
        return True
    if "provider_misconfigured" in blob and "503" in blob:
        return True

    return False


def dedupe_log_errors(issues: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Keep the oldest issue per fingerprint; drop expected noise and non-errors."""
    sorted_issues = sorted(
        issues,
        key=lambda i: (
            str(i.get("created_at") or ""),
            int(i.get("number") or 0),
        ),
    )
    seen: set[str] = set()
    out: list[dict[str, Any]] = []
    for issue in sorted_issues:
        labels = _labels(issue)
        if "log-error" not in labels and not str(issue.get("title") or "").startswith(
            "log-error:"
        ):
            continue
        if severity_of(issue) != "error":
            continue
        if is_expected_noise(issue):
            continue
        fp = fingerprint_of(issue) or f"num:{issue.get('number')}"
        if fp in seen:
            continue
        seen.add(fp)
        out.append(issue)
    return out


def plan_seed_actions(state: dict[str, Any]) -> dict[str, Any]:
    """Plan seed actions from a resolver queue snapshot.

    Expected state keys (all optional with safe defaults):
      eligible_issue_count: int
      max_seed: int (default 5)
      open_refactor_count: int
      upstream: {updates_available: bool, open_upstream_sync_issue: bool,
                 ticket_count?: int}
      log_error_candidates: list[issue dict]
    """
    eligible = int(state.get("eligible_issue_count") or 0)
    max_seed = int(state.get("max_seed") or DEFAULT_MAX_SEED)
    if max_seed < 1:
        max_seed = DEFAULT_MAX_SEED

    result: dict[str, Any] = {
        "seed": False,
        "reason": "",
        "fallback_path": list(FALLBACK_PATH),
        "cap": max_seed,
        "actions": [],
        "skipped": [],
    }

    if eligible > 0:
        result["reason"] = (
            f"queue has {eligible} eligible issue(s); seed step not needed"
        )
        return result

    result["seed"] = True
    actions: list[dict[str, Any]] = []
    skipped: list[dict[str, Any]] = []
    remaining = max_seed

    upstream = state.get("upstream") or {}
    if not isinstance(upstream, dict):
        upstream = {}
    updates = bool(upstream.get("updates_available"))
    open_upstream = bool(upstream.get("open_upstream_sync_issue"))
    ticket_count = int(upstream.get("ticket_count") or 1)

    # (a) upstream-sync
    if remaining > 0 and updates and not open_upstream:
        n = min(max(ticket_count, 1), remaining)
        actions.append(
            {
                "kind": "upstream-sync",
                "count": n,
                "reason": (
                    "empty queue: file next unported weave-os/router feature "
                    f"ticket(s) (cap {n})"
                ),
            }
        )
        remaining -= n
    elif updates and open_upstream:
        skipped.append(
            {
                "kind": "upstream-sync",
                "reason": "updates available but an upstream-sync issue is already open",
            }
        )
    elif not updates:
        skipped.append(
            {
                "kind": "upstream-sync",
                "reason": "no unported upstream delta vs watermark",
            }
        )

    # (b) foreman-refactor — only when (a) did not seed anything
    open_refactor = int(state.get("open_refactor_count") or 0)
    if remaining > 0 and not actions:
        if open_refactor == 0:
            actions.append(
                {
                    "kind": "foreman-refactor",
                    "count": 1,
                    "reason": (
                        "empty queue + no upstream delta: foreman files one "
                        "refactor/hardening issue (maxOpenIssues=1; allowed "
                        "outside the once-a-day cadence when seeding)"
                    ),
                }
            )
            remaining -= 1
        else:
            skipped.append(
                {
                    "kind": "foreman-refactor",
                    "reason": (
                        f"{open_refactor} open refactor issue(s); never file a second"
                    ),
                }
            )
    elif actions and remaining > 0:
        skipped.append(
            {
                "kind": "foreman-refactor",
                "reason": "skipped because upstream-sync already seeded this sweep",
            }
        )

    # (c) promote-log-error — only when neither (a) nor (b) seeded
    candidates = state.get("log_error_candidates") or []
    if not isinstance(candidates, list):
        candidates = []
    promotable = dedupe_log_errors(candidates)

    if remaining > 0 and not actions:
        for issue in promotable:
            if remaining <= 0:
                break
            number = issue.get("number")
            actions.append(
                {
                    "kind": "promote-log-error",
                    "issue": number,
                    "fingerprint": fingerprint_of(issue),
                    "count": 1,
                    "reason": (
                        f"empty queue: promote oldest severity=error log-error "
                        f"#{number} (drop no-auto after dedupe; not expected noise)"
                    ),
                }
            )
            remaining -= 1
        if not actions:
            skipped.append(
                {
                    "kind": "promote-log-error",
                    "reason": (
                        "no promotable severity=error log-error after dedupe "
                        "and expected-noise filter"
                    ),
                }
            )
    elif actions:
        skipped.append(
            {
                "kind": "promote-log-error",
                "reason": "skipped because an earlier fallback step already seeded",
            }
        )

    # Record noise / warning skips for audit.
    for issue in candidates:
        if is_expected_noise(issue):
            skipped.append(
                {
                    "kind": "promote-log-error",
                    "issue": issue.get("number"),
                    "reason": "expected log noise — keep no-auto / do not promote",
                }
            )
        elif severity_of(issue) != "error":
            skipped.append(
                {
                    "kind": "promote-log-error",
                    "issue": issue.get("number"),
                    "reason": f"severity={severity_of(issue)!r} (only error is eligible)",
                }
            )

    result["actions"] = actions
    result["skipped"] = skipped
    if not actions:
        result["reason"] = (
            "empty queue but every fallback step was blocked; "
            "log the decision and retry next sweep"
        )
    else:
        kinds = ", ".join(a["kind"] for a in actions)
        result["reason"] = f"seeded {len(actions)} action(s) via {kinds}"
    return result


def render_decision_markdown(plan: dict[str, Any]) -> str:
    """Markdown block the resolver appends to seeded issue bodies / sweep logs."""
    lines = [
        "### Queue seed decision",
        "",
        f"- Seed: **{'yes' if plan.get('seed') else 'no'}**",
        f"- Cap: `{plan.get('cap')}` (x-pstack.implementParallelism)",
        f"- Fallback path: `{' → '.join(plan.get('fallback_path') or FALLBACK_PATH)}`",
        f"- Reason: {plan.get('reason')}",
        "",
    ]
    actions = plan.get("actions") or []
    if actions:
        lines.append("Actions:")
        for action in actions:
            issue = action.get("issue")
            suffix = f" → #{issue}" if issue is not None else ""
            lines.append(
                f"- `{action.get('kind')}`{suffix}: {action.get('reason')}"
            )
        lines.append("")
    return "\n".join(lines)


def load_state(path: Path | None, raw_json: str | None) -> dict[str, Any]:
    if raw_json:
        data = json.loads(raw_json)
    elif path:
        data = json.loads(path.read_text(encoding="utf-8"))
    else:
        raise ValueError("provide --fixture PATH or --stdin JSON")
    if not isinstance(data, dict):
        raise ValueError("state must be a JSON object")
    return data


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--fixture",
        type=Path,
        help="Path to a queue snapshot JSON (offline / tests)",
    )
    parser.add_argument(
        "--stdin",
        action="store_true",
        help="Read queue snapshot JSON from stdin",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Print the plan as JSON (default)",
    )
    parser.add_argument(
        "--markdown",
        action="store_true",
        help="Print the decision markdown block",
    )
    parser.add_argument(
        "--print-fallback-path",
        action="store_true",
        help="Print the ordered fallback path as JSON and exit",
    )
    args = parser.parse_args(argv)

    if args.print_fallback_path:
        print(json.dumps(FALLBACK_PATH))
        return 0

    try:
        raw = sys.stdin.read() if args.stdin else None
        state = load_state(args.fixture, raw)
    except (OSError, json.JSONDecodeError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    plan = plan_seed_actions(state)
    if args.markdown and not args.json:
        print(render_decision_markdown(plan))
    else:
        print(json.dumps(plan, indent=2, sort_keys=True))
        if args.markdown:
            print(render_decision_markdown(plan))
    return 0


if __name__ == "__main__":
    sys.exit(main())
