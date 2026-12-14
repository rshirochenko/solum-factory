#!/usr/bin/env python3
"""Detect new weave-os/router releases/commits since the Solum upstream watermark.

Python 3 standard library only (urllib.request, json, argparse, os, sys).
Supports GITHUB_TOKEN when present; works unauthenticated.

Exit codes:
  0 — up to date (or --always-ok / successful --dry-run report with no updates)
  2 — updates found (--check-only without --always-ok)
  1 — error
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_STATE = ROOT / ".factory" / "upstream-sync.json"
API_ROOT = "https://api.github.com"

# Path / keyword → Solum crate (ordered; first match wins for primary crate).
PATH_CRATE_RULES: list[tuple[str, str]] = [
    # Gate: never vendor upstream Next.js / Node UI or Python sidecars.
    ("frontend/", "EXCLUDED"),
    ("sidecars/", "EXCLUDED"),
    ("internal/translate", "router-translate"),
    # More specific than internal/proxy → serving.
    ("internal/proxy/sse", "router-sse"),
    ("internal/proxy", "router-serving"),
    ("internal/routingpolicy", "router-serving"),
    ("internal/router", "router-core"),
    ("internal/api/admin", "router-ui"),
    ("internal/api", "router-api"),
    ("internal/server", "router-api"),
    ("internal/providers", "router-providers"),
    ("internal/credentials", "router-providers"),
    ("internal/dispatch", "router-providers"),
    ("internal/policyclient", "router-classifier"),
    ("internal/telemetry", "router-telemetry"),
    ("internal/postgres", "router-db"),
    ("internal/sqlc", "router-db"),
    ("db/migrations", "router-db"),
    ("db/", "router-db"),
]

KEYWORD_CRATE_RULES: list[tuple[str, str]] = [
    ("sse", "router-sse"),
    ("stream", "router-sse"),
    ("translate", "router-translate"),
    ("anthropic", "router-translate"),
    ("failover", "router-serving"),
    ("rescue", "router-serving"),
    ("hmm", "router-hmm"),
    ("classif", "router-classifier"),
    ("telemetry", "router-telemetry"),
    ("otel", "router-telemetry"),
    ("admin", "router-ui"),
    ("/ui", "router-ui"),
    ("dashboard", "EXCLUDED"),  # upstream Next.js dashboard
    # Upstream Node UI / tooling — never mirror as product code.
    ("frontend", "EXCLUDED"),
    ("next.js", "EXCLUDED"),
    ("billing", "EXCLUDED"),
    ("pubsub", "EXCLUDED"),
    ("credit", "EXCLUDED"),
    ("subscription pool", "EXCLUDED"),
    ("npm", "EXCLUDED"),
    ("pnpm", "EXCLUDED"),
    ("python sidecar", "EXCLUDED"),
]

EXCLUDE_KEYWORDS = (
    "frontend/",
    "sidecars/",
    "pubsub",
    "billing",
    "credit ledger",
    "subscription pool",
    "gcs",
    "npm",
    "next.js",
    "pnpm",
    "package.json",
)

KNOWN_CRATES = (
    "router-core",
    "router-api",
    "router-providers",
    "router-sse",
    "router-translate",
    "router-classifier",
    "router-hmm",
    "router-serving",
    "router-telemetry",
    "router-ui",
    "router-db",
)


def load_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as fh:
        return json.load(fh)


def load_state(path: Path) -> dict[str, Any]:
    data = load_json(path)
    if not isinstance(data, dict):
        raise ValueError(f"{path}: expected object")
    for key in ("upstream_repo", "default_branch", "last_synced_sha"):
        if not data.get(key):
            raise ValueError(f"{path}: missing required field {key!r}")
    return data


def github_headers() -> dict[str, str]:
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "solum-factory-upstream-sync",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def http_get_json(url: str, *, dry_run: bool = False) -> Any:
    if dry_run:
        raise RuntimeError(f"network call blocked in --dry-run: {url}")
    req = urllib.request.Request(url, headers=github_headers())
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            body = resp.read().decode("utf-8")
            return json.loads(body)
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"GET {url} failed: HTTP {exc.code}: {detail[:400]}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"GET {url} failed: {exc}") from exc


def api_get(owner: str, repo: str, path: str, *, query: dict[str, str] | None = None, dry_run: bool = False) -> Any:
    qs = f"?{urllib.parse.urlencode(query)}" if query else ""
    return http_get_json(f"{API_ROOT}/repos/{owner}/{repo}/{path}{qs}", dry_run=dry_run)


def split_repo(repo: str) -> tuple[str, str]:
    parts = repo.split("/")
    if len(parts) != 2 or not parts[0] or not parts[1]:
        raise ValueError(f"upstream_repo must be owner/name, got {repo!r}")
    return parts[0], parts[1]


def categorize_text(text: str, files: list[str] | None = None) -> dict[str, Any]:
    """Map an upstream change description/paths to Solum crates + Gate flags."""
    hay = (text or "").lower()
    path_crates: list[str] = []
    excluded_reasons: list[str] = []
    path_hits = 0

    for path in files or []:
        pl = path.lower()
        matched = False
        for needle, crate in PATH_CRATE_RULES:
            if needle in pl:
                matched = True
                path_hits += 1
                if crate == "EXCLUDED":
                    excluded_reasons.append(f"path:{path}")
                elif crate not in path_crates:
                    path_crates.append(crate)
                break
        if not matched:
            for kw in EXCLUDE_KEYWORDS:
                if kw in pl:
                    excluded_reasons.append(f"path:{path} ({kw})")
                    path_hits += 1
                    break

    keyword_crates: list[str] = []
    keyword_excluded = False
    for needle, crate in KEYWORD_CRATE_RULES:
        if needle in hay:
            if crate == "EXCLUDED":
                keyword_excluded = True
                excluded_reasons.append(f"keyword:{needle}")
            elif crate not in keyword_crates:
                keyword_crates.append(crate)

    # Path exclusions win: a change that only touches Gate-excluded trees is excluded,
    # even if commit message keywords mention HMM/UI mirror crates.
    if path_hits and not path_crates and excluded_reasons:
        return {
            "crates": [],
            "excluded_reasons": sorted(set(excluded_reasons)),
            "gate_flag": "excluded",
        }

    # Message-only / strong Gate excludes (frontend, Next.js, dashboard, …): do not
    # let incidental words like "admin" promote an excluded change into mixed/mirror.
    strong_msg_exclude = keyword_excluded and not path_crates
    if strong_msg_exclude:
        return {
            "crates": [],
            "excluded_reasons": sorted(set(excluded_reasons)),
            "gate_flag": "excluded",
        }

    crates: list[str] = []
    for crate in path_crates + keyword_crates:
        if crate not in crates:
            crates.append(crate)

    if not crates and not excluded_reasons:
        crates = ["router-core"]  # default bucket for unclassified router changes

    if excluded_reasons and not crates:
        gate_flag = "excluded"
    elif excluded_reasons:
        gate_flag = "mixed"
    else:
        gate_flag = "mirror"

    return {
        "crates": crates,
        "excluded_reasons": sorted(set(excluded_reasons)),
        "gate_flag": gate_flag,
    }


def normalize_release(item: dict[str, Any]) -> dict[str, Any]:
    tag = item.get("tag_name") or item.get("name") or ""
    body = item.get("body") or ""
    cats = categorize_text(f"{tag}\n{item.get('name') or ''}\n{body}")
    return {
        "kind": "release",
        "id": tag or str(item.get("id")),
        "tag": tag,
        "name": item.get("name") or tag,
        "sha": (item.get("target_commitish") if len(str(item.get("target_commitish") or "")) == 40 else None),
        "published_at": item.get("published_at") or item.get("created_at"),
        "html_url": item.get("html_url"),
        "prerelease": bool(item.get("prerelease")),
        "body": body.strip(),
        **cats,
    }


def normalize_tag(item: dict[str, Any]) -> dict[str, Any]:
    name = item.get("name") or ""
    commit = item.get("commit") or {}
    sha = commit.get("sha")
    cats = categorize_text(name)
    return {
        "kind": "tag",
        "id": name,
        "tag": name,
        "name": name,
        "sha": sha,
        "published_at": None,
        "html_url": f"https://github.com/weave-os/router/releases/tag/{urllib.parse.quote(name)}"
        if name
        else None,
        "prerelease": False,
        "body": "",
        **cats,
    }


def extract_commit_files(item: dict[str, Any]) -> list[str]:
    files: list[str] = []
    if isinstance(item.get("files"), list):
        for entry in item["files"]:
            if isinstance(entry, dict) and entry.get("filename"):
                files.append(str(entry["filename"]))
            elif isinstance(entry, str):
                files.append(entry)
    return files


def normalize_commit(item: dict[str, Any]) -> dict[str, Any]:
    sha = item.get("sha") or ""
    commit = item.get("commit") or {}
    message = (commit.get("message") or "").strip()
    title = message.split("\n", 1)[0]
    files = extract_commit_files(item)
    cats = categorize_text(message, files)
    author = ((commit.get("author") or {}).get("date")) or ((commit.get("committer") or {}).get("date"))
    return {
        "kind": "commit",
        "id": sha[:12],
        "tag": None,
        "name": title,
        "sha": sha,
        "published_at": author,
        "html_url": item.get("html_url"),
        "prerelease": False,
        "body": message,
        "files": files,
        "files_enriched": bool(files) or bool(item.get("_files_enriched")),
        **cats,
    }


def commit_needs_file_enrichment(item: dict[str, Any]) -> bool:
    """GitHub commit *list* payloads omit files; detail/compare include them."""
    return not extract_commit_files(item)


def enrich_commit_files(
    owner: str,
    repo: str,
    commits: list[dict[str, Any]],
    *,
    dry_run: bool = False,
) -> list[dict[str, Any]]:
    """Fetch per-commit file lists when the list endpoint omitted them."""
    enriched: list[dict[str, Any]] = []
    for item in commits:
        if not commit_needs_file_enrichment(item):
            item = dict(item)
            item["_files_enriched"] = True
            enriched.append(item)
            continue
        sha = item.get("sha")
        if not sha:
            enriched.append(item)
            continue
        detail = api_get(owner, repo, f"commits/{sha}", dry_run=dry_run)
        if not isinstance(detail, dict):
            enriched.append(item)
            continue
        merged = dict(item)
        merged["files"] = detail.get("files") or []
        merged["stats"] = detail.get("stats") or item.get("stats")
        merged["_files_enriched"] = True
        # Prefer detail message/html_url when present.
        if detail.get("html_url"):
            merged["html_url"] = detail["html_url"]
        if detail.get("commit"):
            merged["commit"] = detail["commit"]
        enriched.append(merged)
    return enriched


def filter_new_since(items: list[dict[str, Any]], last_sha: str, last_tag: str | None) -> list[dict[str, Any]]:
    """Keep items newer than the watermark (by published order / position)."""
    out: list[dict[str, Any]] = []
    for item in items:
        if last_tag and item.get("tag") == last_tag:
            break
        if item.get("sha") and item["sha"] == last_sha:
            break
        if item.get("id") == last_sha or item.get("id") == (last_sha[:12] if last_sha else None):
            break
        out.append(item)
    return out


def fetch_updates(
    state: dict[str, Any],
    *,
    fixture: dict[str, Any] | None = None,
    dry_run: bool = False,
    max_commits: int = 30,
) -> dict[str, Any]:
    owner, repo = split_repo(state["upstream_repo"])
    last_sha = state["last_synced_sha"]
    last_tag = state.get("last_synced_tag")
    branch = state.get("default_branch") or "main"

    if fixture is not None:
        releases = [normalize_release(r) for r in fixture.get("releases") or []]
        tags = [normalize_tag(t) for t in fixture.get("tags") or []]
        # Fixtures may omit files to exercise message-only categorization.
        commits = [normalize_commit(c) for c in fixture.get("commits") or []]
        head_sha = fixture.get("head_sha") or (commits[0]["sha"] if commits else last_sha)
        source = "fixture"
    else:
        if dry_run:
            raise RuntimeError("--dry-run without --fixture cannot contact the network")
        releases_raw = api_get(owner, repo, "releases", query={"per_page": "30"})
        tags_raw = api_get(owner, repo, "tags", query={"per_page": "30"})
        commits_raw = api_get(
            owner,
            repo,
            "commits",
            query={"sha": branch, "per_page": str(max_commits)},
        )
        releases = [normalize_release(r) for r in releases_raw]
        tags = [normalize_tag(t) for t in tags_raw]
        head = api_get(owner, repo, f"commits/{branch}")
        head_sha = head.get("sha") or (
            (commits_raw[0].get("sha") if commits_raw else None) or last_sha
        )

        # List payloads lack `files`. Enrich only commits newer than the watermark.
        newer_raw: list[dict[str, Any]] = []
        for raw in commits_raw:
            if raw.get("sha") == last_sha:
                break
            newer_raw.append(raw)
        enriched_raw = enrich_commit_files(owner, repo, newer_raw, dry_run=dry_run)
        # Keep watermark sentinel (unenriched) so slicing still works if needed.
        commits = [normalize_commit(c) for c in enriched_raw]
        for raw in commits_raw:
            if raw.get("sha") == last_sha:
                commits.append(normalize_commit(raw))
                break
        source = "github"

    # Prefer formal releases; if none newer than watermark, fall back to router-* tags, then commits.
    new_releases = filter_new_since(releases, last_sha, last_tag)
    # Ignore non-router artifact releases (e.g. hmm-model-*) when falling back unless body suggests router code.
    router_releases = [
        r
        for r in new_releases
        if (r.get("tag") or "").startswith("router-")
        or "router" in (r.get("name") or "").lower()
    ]

    new_tags = [
        t
        for t in filter_new_since(tags, last_sha, last_tag)
        if (t.get("tag") or "").startswith("router-")
    ]

    new_commits: list[dict[str, Any]] = []
    if head_sha != last_sha:
        # Stop when we hit the watermark sha in the commit list
        for c in commits:
            if c.get("sha") == last_sha:
                break
            new_commits.append(c)

    if router_releases:
        primary = router_releases
        mode = "releases"
    elif new_tags:
        # Tag names alone lack path context. Prefer enriched commits in the
        # watermark→head window for ticket breakdown; keep tag as version label.
        if new_commits:
            primary = new_commits
            mode = "tag-commits"
        else:
            primary = new_tags
            mode = "tags"
    else:
        primary = new_commits
        mode = "commits"

    up_to_date = head_sha == last_sha and not primary

    version_label = None
    if mode == "tag-commits" and new_tags:
        version_label = new_tags[0].get("tag") or f"main@{head_sha[:12]}"
    elif primary and primary[0].get("tag"):
        version_label = primary[0]["tag"]
    elif primary and mode == "commits":
        version_label = f"main@{head_sha[:12]}"
    else:
        version_label = last_tag or f"sha-{last_sha[:12]}"

    tickets = build_ticket_templates(primary, version_label)

    return {
        "upstream_repo": state["upstream_repo"],
        "default_branch": branch,
        "last_synced_tag": last_tag,
        "last_synced_sha": last_sha,
        "last_synced_date": state.get("last_synced_date"),
        "head_sha": head_sha,
        "up_to_date": up_to_date,
        "update_count": len(primary),
        "mode": mode,
        "source": source,
        "updates": primary,
        "all_new_releases": router_releases,
        "all_new_tags": new_tags,
        "all_new_commits_sample": new_commits[: max_commits],
        "tickets": tickets,
        "mirror_rules": state.get("mirror_rules") or {},
        "labels": state.get("labels")
        or ["factory:solum", "factory:router", "upstream-sync"],
    }


def build_ticket_templates(updates: list[dict[str, Any]], version: str) -> list[dict[str, Any]]:
    tickets: list[dict[str, Any]] = []
    n = 0
    for item in updates:
        if item.get("gate_flag") == "excluded":
            continue
        n += 1
        short = (item.get("name") or item.get("id") or "change").strip()
        if len(short) > 72:
            short = short[:69] + "..."
        crates = item.get("crates") or ["router-core"]
        tickets.append(
            {
                "nn": f"{n:02d}",
                "title": f"[Upstream {version} {n:02d}] {short}",
                "crates": crates,
                "primary_crate": crates[0],
                "depends_on": [] if n == 1 else [f"{n - 1:02d}"],
                "gate_flag": item.get("gate_flag"),
                "excluded_reasons": item.get("excluded_reasons") or [],
                "source_id": item.get("id"),
                "source_url": item.get("html_url"),
                "acceptance_criteria": [
                    f"Mirror behavior into {', '.join(crates)} only (pure Rust).",
                    "No Node.js / Python runtime / excluded SaaS paths introduced.",
                    "router-verify green: cargo fmt --check; cargo clippy --workspace -- -D warnings; cargo test --workspace.",
                    "sqlx migrations remain squashed/clean forward-only if schema changed.",
                ],
            }
        )
    # Final watermark ticket
    if updates:
        tickets.append(
            {
                "nn": f"{len(tickets) + 1:02d}",
                "title": f"[Upstream {version} {len(tickets) + 1:02d}] Advance upstream-sync watermark",
                "crates": [],
                "primary_crate": None,
                "depends_on": [t["nn"] for t in tickets],
                "gate_flag": "watermark",
                "excluded_reasons": [],
                "source_id": None,
                "source_url": None,
                "acceptance_criteria": [
                    "Update .factory/upstream-sync.json last_synced_tag/sha/date to mirrored head.",
                    "Close the parent upstream-sync tracking issue.",
                ],
            }
        )
    return tickets


def render_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = []
    lines.append(f"# Upstream sync report — `{report['upstream_repo']}`")
    lines.append("")
    lines.append(f"- Watermark: tag `{report.get('last_synced_tag')}` / sha `{report['last_synced_sha'][:12]}`")
    lines.append(f"- Upstream head (`{report['default_branch']}`): `{report['head_sha'][:12]}`")
    lines.append(f"- Mode: `{report['mode']}` (source: {report['source']})")
    status = "up to date" if report["up_to_date"] else f"{report['update_count']} update(s)"
    lines.append(f"- Status: **{status}**")
    lines.append("")

    rules = report.get("mirror_rules") or {}
    if rules.get("exclude"):
        lines.append("## Gate exclusions (do not mirror)")
        for item in rules["exclude"]:
            lines.append(f"- {item}")
        lines.append("")

    lines.append("## Updates")
    if not report["updates"]:
        lines.append("_No new releases/tags/commits since watermark._")
        lines.append("")
    else:
        for u in report["updates"]:
            flag = u.get("gate_flag") or "mirror"
            crates = ", ".join(u.get("crates") or []) or "(none)"
            lines.append(f"### {u.get('kind')}: {u.get('name')}")
            lines.append(f"- id: `{u.get('id')}`")
            if u.get("tag"):
                lines.append(f"- tag: `{u['tag']}`")
            if u.get("sha"):
                lines.append(f"- sha: `{u['sha'][:12]}`")
            if u.get("published_at"):
                lines.append(f"- date: {u['published_at']}")
            if u.get("html_url"):
                lines.append(f"- url: {u['html_url']}")
            lines.append(f"- crates: {crates}")
            lines.append(f"- gate: `{flag}`")
            if u.get("excluded_reasons"):
                lines.append(f"- excluded notes: {', '.join(u['excluded_reasons'])}")
            lines.append("")

    lines.append("## Ticket-by-ticket breakdown template")
    lines.append("")
    labels = ", ".join(f"`{l}`" for l in report.get("labels") or [])
    lines.append(f"Labels: {labels}")
    lines.append("")
    if not report.get("tickets"):
        lines.append("_No tickets — watermark is current._")
    else:
        for t in report["tickets"]:
            lines.append(f"### {t['title']}")
            lines.append(f"- crates: {', '.join(t['crates']) if t['crates'] else '(watermark)'}")
            if t.get("depends_on"):
                lines.append(f"- depends_on: {', '.join(t['depends_on'])}")
            lines.append("- acceptance:")
            for ac in t["acceptance_criteria"]:
                lines.append(f"  - {ac}")
            lines.append("")

    lines.append("## Next steps")
    lines.append("1. Run the `upstream-sync` skill (Spec → Gate → Breakdown).")
    lines.append("2. File issues from the template above.")
    lines.append("3. Implement with parallelism ≤ 11 (`gpt-6.2-sol`), verify, review (`gpt-6.3-astra`), auto-merge.")
    lines.append("4. Final ticket advances `.factory/upstream-sync.json`.")
    lines.append("")
    return "\n".join(lines)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--state",
        type=Path,
        default=DEFAULT_STATE,
        help="Path to .factory/upstream-sync.json",
    )
    p.add_argument("--json", action="store_true", help="Emit JSON report on stdout")
    p.add_argument("--markdown", action="store_true", help="Emit Markdown report (default)")
    p.add_argument(
        "--json-out",
        type=Path,
        help="Also write the JSON report to this path (single fetch; use with --markdown)",
    )
    p.add_argument(
        "--check-only",
        action="store_true",
        help="Exit 0 if up to date, 2 if updates found",
    )
    p.add_argument(
        "--always-ok",
        action="store_true",
        help="Always exit 0 after a successful report (for CI reporting)",
    )
    p.add_argument(
        "--dry-run",
        action="store_true",
        help="Refuse network access (use with --fixture)",
    )
    p.add_argument(
        "--fixture",
        type=Path,
        help="Offline fixture JSON (releases/tags/commits/head_sha)",
    )
    p.add_argument("--max-commits", type=int, default=30)
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        state = load_state(args.state)
        fixture = load_json(args.fixture) if args.fixture else None
        if args.dry_run and fixture is None:
            print("error: --dry-run requires --fixture", file=sys.stderr)
            return 1
        report = fetch_updates(
            state,
            fixture=fixture,
            dry_run=args.dry_run,
            max_commits=args.max_commits,
        )
    except Exception as exc:  # noqa: BLE001 — CLI boundary
        print(f"error: {exc}", file=sys.stderr)
        return 1

    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(
            json.dumps(report, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )

    want_json = args.json
    want_md = args.markdown or not args.json

    if want_json and not want_md:
        json.dump(report, sys.stdout, indent=2, sort_keys=True)
        sys.stdout.write("\n")
    elif want_json and args.markdown:
        # Both on stdout: markdown primary, JSON in an HTML comment.
        sys.stdout.write(render_markdown(report))
        sys.stdout.write("\n<!-- JSON\n")
        json.dump(report, sys.stdout, indent=2, sort_keys=True)
        sys.stdout.write("\n-->\n")
    else:
        sys.stdout.write(render_markdown(report))

    if args.always_ok:
        return 0
    if args.check_only:
        return 0 if report["up_to_date"] else 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
