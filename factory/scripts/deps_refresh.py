#!/usr/bin/env python3
"""Weekly dependency freshness report for Solum (crates, toolchain, Actions, Wrangler, upstream).

Python 3 standard library only. Optional live tools: cargo, cargo-outdated, rustc, git.
Supports --fixture for offline unit tests (no network).

Exit codes:
  0 — nothing outdated
  2 — one or more upgrades available
  1 — error
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

FACTORY_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = FACTORY_ROOT.parent
DEFAULT_STATE = FACTORY_ROOT / ".factory" / "upstream-sync.json"
DEFAULT_TOOLCHAIN = REPO_ROOT / "rust-toolchain.toml"
DEFAULT_WORKFLOWS = REPO_ROOT / ".github" / "workflows"
NPM_REGISTRY = "https://registry.npmjs.org"
GITHUB_API = "https://api.github.com"
RUST_STABLE_TOML = "https://static.rust-lang.org/dist/channel-rust-stable.toml"
USES_RE = re.compile(
    r"(?m)^\s*(?:-\s*)?uses:\s*['\"]?([^@\s'\"]+)@([^'\s\"]+)['\"]?"
)
WRANGLER_PIN_RE = re.compile(
    r"wranglerVersion:\s*[\"']?(\d+(?:\.\d+)*)[\"']?"
    r"|wrangler@(\d+(?:\.\d+)*)"
)


def utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def load_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as fh:
        return json.load(fh)


def gh_headers() -> dict[str, str]:
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "solum-factory-deps-refresh",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def http_get_json(url: str, headers: dict[str, str] | None = None) -> Any:
    req = urllib.request.Request(url, headers=headers or {"User-Agent": "solum-factory-deps-refresh"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))


def http_get_text(url: str, headers: dict[str, str] | None = None) -> str:
    req = urllib.request.Request(url, headers=headers or {"User-Agent": "solum-factory-deps-refresh"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read().decode("utf-8")


def run_cmd(args: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=str(cwd or REPO_ROOT),
        capture_output=True,
        text=True,
        check=False,
    )


def parse_semver(text: str) -> tuple[int, ...]:
    cleaned = text.strip().lstrip("vV")
    parts: list[int] = []
    for piece in cleaned.split("."):
        m = re.match(r"^(\d+)", piece)
        if not m:
            break
        parts.append(int(m.group(1)))
    return tuple(parts) if parts else (0,)


def semver_gt(a: str, b: str) -> bool:
    return parse_semver(a) > parse_semver(b)


def git_sha() -> str:
    proc = run_cmd(["git", "rev-parse", "HEAD"])
    if proc.returncode == 0:
        return proc.stdout.strip()
    return "unknown"


# --- crates -----------------------------------------------------------------


def _dep_kind(current: str, latest: str) -> str:
    cur = parse_semver(current)
    lat = parse_semver(latest)
    if lat[0] > cur[0]:
        return "major"
    # Cargo semver: 0.y.z → bumping y is breaking (treat as major for triage).
    if cur[0] == 0 and len(lat) > 1 and len(cur) > 1 and lat[1] > cur[1]:
        return "major"
    if len(lat) > 1 and len(cur) > 1 and lat[1] > cur[1]:
        return "minor"
    return "patch"


def collect_crates_from_outdated(raw: Any) -> list[dict[str, str]]:
    """Normalize cargo-outdated JSON / NDJSON (several shapes) into rows."""
    rows: list[dict[str, str]] = []
    seen: set[tuple[str, str, str]] = set()

    def add(name: str, current: str, latest: str) -> None:
        name = name.strip()
        current = current.strip()
        latest = latest.strip()
        if not name or not current or not latest or current == latest:
            return
        if latest.lower() in {"removed", "---", "null"}:
            return
        if not re.match(r"^\d+", latest.lstrip("v")):
            return
        if not semver_gt(latest, current):
            return
        key = (name, current, latest)
        if key in seen:
            return
        seen.add(key)
        rows.append(
            {
                "name": name,
                "current": current,
                "latest": latest,
                "kind": _dep_kind(current, latest),
            }
        )

    def walk_dep_list(deps: Any) -> None:
        if not isinstance(deps, list):
            return
        for dep in deps:
            if not isinstance(dep, dict):
                continue
            add(
                str(dep.get("name") or dep.get("crate") or ""),
                str(dep.get("project") or dep.get("version") or ""),
                str(dep.get("latest") or dep.get("newest") or ""),
            )

    def walk_obj(obj: Any) -> None:
        if isinstance(obj, list):
            for item in obj:
                walk_obj(item)
            return
        if not isinstance(obj, dict):
            return
        # cargo-outdated 0.20 workspace member object
        walk_dep_list(obj.get("workspace_dependencies"))
        walk_dep_list(obj.get("dependencies"))
        walk_dep_list(obj.get("deps"))
        crates = obj.get("crates")
        if isinstance(crates, list):
            for crate in crates:
                walk_obj(crate)

    walk_obj(raw)
    rows.sort(key=lambda r: (r["kind"] != "major", r["name"]))
    return rows


def parse_outdated_stdout(text: str) -> list[dict[str, str]]:
    """Parse cargo-outdated --format json (single object or NDJSON lines)."""
    stripped = text.strip()
    if not stripped:
        return []
    # Prefer NDJSON (cargo-outdated 0.18+ emits one object per workspace member).
    records: list[Any] = []
    ndjson = True
    for line in stripped.splitlines():
        line = line.strip()
        if not line:
            continue
        if not line.startswith("{"):
            ndjson = False
            break
        try:
            records.append(json.loads(line))
        except json.JSONDecodeError:
            ndjson = False
            break
    if ndjson and records:
        return collect_crates_from_outdated(records)
    try:
        return collect_crates_from_outdated(json.loads(stripped))
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"cargo outdated produced invalid JSON: {exc}") from exc


def live_crates() -> list[dict[str, str]]:
    if run_cmd(["cargo", "outdated", "--version"]).returncode != 0:
        raise RuntimeError(
            "cargo-outdated is required for live crate checks "
            "(install: cargo binstall cargo-outdated)"
        )
    # Root deps only (--root-deps-only): actionable direct upgrades, including majors.
    proc = run_cmd(
        [
            "cargo",
            "outdated",
            "--workspace",
            "--root-deps-only",
            "--exit-code",
            "0",
            "--format",
            "json",
        ]
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"cargo outdated failed ({proc.returncode}): {proc.stderr or proc.stdout}"
        )
    return parse_outdated_stdout(proc.stdout or "")


# --- toolchain --------------------------------------------------------------


def read_toolchain_channel(path: Path) -> str:
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    channel = (data.get("toolchain") or {}).get("channel")
    if not channel:
        raise ValueError(f"{path}: missing toolchain.channel")
    return str(channel).strip()


def live_rustc_version() -> str:
    proc = run_cmd(["rustc", "--version"])
    if proc.returncode != 0:
        raise RuntimeError(f"rustc --version failed: {proc.stderr}")
    # rustc 1.85.0 (....)
    m = re.search(r"rustc\s+(\d+\.\d+\.\d+)", proc.stdout)
    if not m:
        raise RuntimeError(f"unrecognized rustc --version: {proc.stdout!r}")
    return m.group(1)


def live_stable_channel_version() -> str:
    text = http_get_text(RUST_STABLE_TOML)
    # channel-rust-stable.toml has: [pkg.rust] version = "1.xx.y (hash date)"
    m = re.search(r'(?m)^\[pkg\.rust\]\s*\n(?:.*\n)*?version\s*=\s*"([^"]+)"', text)
    if not m:
        # Fallback: first version = "N.N.N
        m = re.search(r'version\s*=\s*"(\d+\.\d+\.\d+)', text)
    if not m:
        raise RuntimeError("could not parse channel-rust-stable.toml version")
    ver = m.group(1).split()[0]
    return ver


def check_toolchain(channel: str, current: str | None, latest: str | None) -> dict[str, Any]:
    out: dict[str, Any] = {
        "channel": channel,
        "current": current,
        "latest": latest,
        "outdated": False,
    }
    if channel not in ("stable", "beta", "nightly") and re.match(r"^\d+\.\d+", channel):
        # Pinned version channel — compare pin to latest stable if provided.
        out["current"] = channel
        if latest and semver_gt(latest, channel):
            out["outdated"] = True
        return out
    if channel == "stable" and current and latest and semver_gt(latest, current):
        out["outdated"] = True
    return out


# --- GitHub Actions ---------------------------------------------------------


def collect_action_pins(workflows_dir: Path) -> dict[str, str]:
    """Map action repo → pinned ref (first seen wins for reporting uniqueness)."""
    pins: dict[str, str] = {}
    for path in sorted(workflows_dir.glob("*.yml")) + sorted(workflows_dir.glob("*.yaml")):
        text = path.read_text(encoding="utf-8")
        for match in USES_RE.finditer(text):
            action, ref = match.group(1), match.group(2)
            if action.startswith("./") or action.startswith("docker://"):
                continue
            # Prefer reporting the most conservative (lowest) major when duplicates differ.
            if action not in pins:
                pins[action] = ref
            else:
                if ref != pins[action] and parse_semver(ref) < parse_semver(pins[action]):
                    pins[action] = ref
    return pins


def latest_action_tag(action: str) -> str | None:
    # actions/checkout → repos/actions/checkout/releases/latest
    if action.count("/") != 1:
        # Nested actions like github/codeql-action/init — use parent repo.
        parts = action.split("/")
        if len(parts) < 2:
            return None
        owner, repo = parts[0], parts[1]
    else:
        owner, repo = action.split("/")
    url = f"{GITHUB_API}/repos/{owner}/{repo}/releases/latest"
    try:
        data = http_get_json(url, headers=gh_headers())
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            # Fall back to tags
            tags_url = f"{GITHUB_API}/repos/{owner}/{repo}/tags?per_page=20"
            tags = http_get_json(tags_url, headers=gh_headers())
            if not isinstance(tags, list) or not tags:
                return None
            for tag in tags:
                name = str(tag.get("name") or "")
                if re.match(r"^v?\d+", name):
                    return name
            return str(tags[0].get("name") or "") or None
        raise
    tag = data.get("tag_name")
    return str(tag) if tag else None


def is_floating_ref(ref: str) -> bool:
    return ref in {"main", "master", "stable", "beta", "nightly", "latest"} or ref.startswith(
        ("refs/", "sha:")
    )


def check_actions(pins: dict[str, str], latest_map: dict[str, str | None]) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    for action, current in sorted(pins.items()):
        if is_floating_ref(current):
            continue
        latest = latest_map.get(action)
        if not latest:
            continue
        # Compare major tags primarily (v4 vs v5); also report when patch behind on same major.
        if parse_semver(latest) > parse_semver(current):
            rows.append(
                {
                    "action": action,
                    "current": current,
                    "latest": latest,
                }
            )
    return rows


# --- Wrangler ---------------------------------------------------------------


def find_wrangler_pin(repo_root: Path) -> str:
    candidates = [
        repo_root / ".github" / "workflows" / "deploy-cloudflare.yml",
        repo_root / "backend" / "wrangler.jsonc",
        repo_root / "backend" / "docs" / "DEPLOYMENT.md",
    ]
    for path in candidates:
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        m = WRANGLER_PIN_RE.search(text)
        if m:
            return m.group(1) or m.group(2)
    return "4"


def live_wrangler_latest() -> str:
    data = http_get_json(f"{NPM_REGISTRY}/wrangler/latest")
    ver = data.get("version")
    if not ver:
        raise RuntimeError("npm registry wrangler/latest missing version")
    return str(ver)


def check_wrangler(current_pin: str, latest: str | None) -> dict[str, Any]:
    out: dict[str, Any] = {
        "current_pin": current_pin,
        "latest": latest,
        "latest_major": parse_semver(latest)[0] if latest else None,
        "outdated": False,
    }
    if latest and parse_semver(latest)[0] > parse_semver(current_pin)[0]:
        out["outdated"] = True
    return out


# --- upstream ---------------------------------------------------------------


def live_upstream_latest_tag(repo: str) -> str | None:
    url = f"{GITHUB_API}/repos/{repo}/tags?per_page=30"
    tags = http_get_json(url, headers=gh_headers())
    if not isinstance(tags, list):
        return None
    for tag in tags:
        name = str(tag.get("name") or "")
        if name.startswith("router-v") or re.match(r"^v?\d+\.\d+", name):
            return name
    return str(tags[0].get("name") or "") if tags else None


def check_upstream(watermark: str | None, latest: str | None) -> dict[str, Any]:
    out: dict[str, Any] = {
        "watermark_tag": watermark,
        "latest_tag": latest,
        "outdated": False,
    }
    if watermark and latest and watermark != latest:
        # Prefer semver compare when both look like router-vX.Y.Z
        wm = watermark.removeprefix("router-v").lstrip("v")
        lt = latest.removeprefix("router-v").lstrip("v")
        if re.match(r"^\d+\.\d+", wm) and re.match(r"^\d+\.\d+", lt):
            out["outdated"] = semver_gt(lt, wm)
        else:
            out["outdated"] = True
    return out


# --- report -----------------------------------------------------------------


def build_report(sections: dict[str, Any], source: str) -> dict[str, Any]:
    crates = sections.get("crates") or []
    actions = sections.get("actions") or []
    toolchain = sections.get("toolchain") or {}
    wrangler = sections.get("wrangler") or {}
    upstream = sections.get("upstream") or {}
    update_count = (
        len(crates)
        + len(actions)
        + (1 if toolchain.get("outdated") else 0)
        + (1 if wrangler.get("outdated") else 0)
        + (1 if upstream.get("outdated") else 0)
    )
    return {
        "schema_version": 1,
        "generated_at": utc_now(),
        "git_sha": git_sha(),
        "source": source,
        "up_to_date": update_count == 0,
        "update_count": update_count,
        "sections": {
            "crates": crates,
            "toolchain": toolchain,
            "actions": actions,
            "wrangler": wrangler,
            "upstream": upstream,
        },
    }


def render_markdown(report: dict[str, Any]) -> str:
    sections = report["sections"]
    lines: list[str] = [
        "## Dependency freshness report",
        "",
        f"- Generated: `{report['generated_at']}`",
        f"- Commit: `{report['git_sha']}`",
        f"- Source: `{report['source']}`",
        f"- Updates available: **{report['update_count']}**",
        "",
        "The issue loop should open a PR that applies safe upgrades and keeps every",
        "gate green. Fix code for major bumps — never weaken specs, theorems,",
        "harnesses, tests, or gates.",
        "",
        "Labels: `deps-refresh`, `factory:solum`, `factory:router`.",
        "Docs: `factory/docs/DEPS_REFRESH.md`.",
        "",
    ]

    crates = sections["crates"]
    lines.append("### Crates (`cargo outdated`)")
    lines.append("")
    if not crates:
        lines.append("_No outdated crates reported._")
    else:
        lines.append("| Crate | Current | Latest | Kind |")
        lines.append("|---|---|---|---|")
        for row in crates:
            lines.append(
                f"| `{row['name']}` | `{row['current']}` | `{row['latest']}` | {row['kind']} |"
            )
    lines.append("")

    tc = sections["toolchain"]
    lines.append("### Rust toolchain")
    lines.append("")
    lines.append(f"- Channel: `{tc.get('channel')}`")
    lines.append(f"- Current rustc: `{tc.get('current')}`")
    lines.append(f"- Latest stable: `{tc.get('latest')}`")
    lines.append(f"- Outdated: **{bool(tc.get('outdated'))}**")
    lines.append("")

    actions = sections["actions"]
    lines.append("### GitHub Actions")
    lines.append("")
    if not actions:
        lines.append("_Pinned Actions refs are current (floating `@main`/`@stable` skipped)._")
    else:
        lines.append("| Action | Current | Latest |")
        lines.append("|---|---|---|")
        for row in actions:
            lines.append(
                f"| `{row['action']}` | `{row['current']}` | `{row['latest']}` |"
            )
    lines.append("")

    wr = sections["wrangler"]
    lines.append("### Wrangler")
    lines.append("")
    lines.append(f"- Pinned major / version: `{wr.get('current_pin')}`")
    lines.append(f"- Latest npm `wrangler`: `{wr.get('latest')}`")
    lines.append(f"- Outdated (newer major): **{bool(wr.get('outdated'))}**")
    lines.append("")

    up = sections["upstream"]
    lines.append("### Upstream `weave-os/router` watermark")
    lines.append("")
    lines.append(f"- Watermark tag: `{up.get('watermark_tag')}`")
    lines.append(f"- Latest tag: `{up.get('latest_tag')}`")
    lines.append(f"- Outdated: **{bool(up.get('outdated'))}**")
    lines.append("")
    lines.append("State file: `factory/.factory/upstream-sync.json`.")
    lines.append("")
    return "\n".join(lines)


def report_from_fixture(fixture: dict[str, Any]) -> dict[str, Any]:
    sections_in = fixture.get("sections") or fixture
    crates = collect_crates_from_outdated(sections_in.get("crates_raw") or {})
    if "crates" in sections_in and isinstance(sections_in["crates"], list):
        # Prefer explicit rows when provided.
        explicit = []
        for row in sections_in["crates"]:
            if isinstance(row, dict) and row.get("name") and row.get("current") and row.get("latest"):
                explicit.append(
                    {
                        "name": str(row["name"]),
                        "current": str(row["current"]),
                        "latest": str(row["latest"]),
                        "kind": str(row.get("kind") or "patch"),
                    }
                )
        if explicit:
            crates = explicit

    channel = str((sections_in.get("toolchain") or {}).get("channel") or "stable")
    current = (sections_in.get("toolchain") or {}).get("current")
    latest = (sections_in.get("toolchain") or {}).get("latest")
    toolchain = check_toolchain(
        channel,
        str(current) if current is not None else None,
        str(latest) if latest is not None else None,
    )
    if "outdated" in (sections_in.get("toolchain") or {}):
        toolchain["outdated"] = bool(sections_in["toolchain"]["outdated"])

    pins = sections_in.get("action_pins") or {}
    latest_map = sections_in.get("action_latest") or {}
    if "actions" in sections_in and isinstance(sections_in["actions"], list):
        actions = [
            {
                "action": str(r["action"]),
                "current": str(r["current"]),
                "latest": str(r["latest"]),
            }
            for r in sections_in["actions"]
            if isinstance(r, dict)
        ]
    else:
        actions = check_actions(
            {str(k): str(v) for k, v in pins.items()},
            {str(k): (str(v) if v is not None else None) for k, v in latest_map.items()},
        )

    wr_in = sections_in.get("wrangler") or {}
    wrangler = check_wrangler(
        str(wr_in.get("current_pin") or find_wrangler_pin(REPO_ROOT)),
        str(wr_in["latest"]) if wr_in.get("latest") is not None else None,
    )
    if "outdated" in wr_in:
        wrangler["outdated"] = bool(wr_in["outdated"])

    up_in = sections_in.get("upstream") or {}
    watermark = up_in.get("watermark_tag")
    if watermark is None and DEFAULT_STATE.is_file():
        state = load_json(DEFAULT_STATE)
        watermark = state.get("last_synced_tag")
    upstream = check_upstream(
        str(watermark) if watermark else None,
        str(up_in["latest_tag"]) if up_in.get("latest_tag") is not None else None,
    )
    if "outdated" in up_in:
        upstream["outdated"] = bool(up_in["outdated"])

    return build_report(
        {
            "crates": crates,
            "toolchain": toolchain,
            "actions": actions,
            "wrangler": wrangler,
            "upstream": upstream,
        },
        source="fixture",
    )


def live_report(state_path: Path, toolchain_path: Path, workflows_dir: Path) -> dict[str, Any]:
    crates = live_crates()
    channel = read_toolchain_channel(toolchain_path)
    current = live_rustc_version()
    latest_stable = live_stable_channel_version()
    toolchain = check_toolchain(channel, current, latest_stable)

    pins = collect_action_pins(workflows_dir)
    latest_map: dict[str, str | None] = {}
    for action in pins:
        if is_floating_ref(pins[action]):
            latest_map[action] = None
            continue
        try:
            latest_map[action] = latest_action_tag(action)
        except Exception as exc:  # noqa: BLE001 — report soft failure per action
            print(f"warning: latest tag for {action}: {exc}", file=sys.stderr)
            latest_map[action] = None
    actions = check_actions(pins, latest_map)

    wr_pin = find_wrangler_pin(REPO_ROOT)
    wr_latest = live_wrangler_latest()
    wrangler = check_wrangler(wr_pin, wr_latest)

    state = load_json(state_path)
    upstream_repo = str(state.get("upstream_repo") or "weave-os/router")
    watermark = state.get("last_synced_tag")
    latest_tag = live_upstream_latest_tag(upstream_repo)
    upstream = check_upstream(
        str(watermark) if watermark else None,
        latest_tag,
    )

    return build_report(
        {
            "crates": crates,
            "toolchain": toolchain,
            "actions": actions,
            "wrangler": wrangler,
            "upstream": upstream,
        },
        source="live",
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--markdown", action="store_true", help="Print markdown report to stdout")
    p.add_argument("--json", action="store_true", help="Print JSON report to stdout")
    p.add_argument("--json-out", type=Path, help="Write JSON report to path")
    p.add_argument("--markdown-out", type=Path, help="Write markdown report to path")
    p.add_argument(
        "--check-only",
        action="store_true",
        help="Exit 2 when updates exist (default with --markdown/--json)",
    )
    p.add_argument("--fixture", type=Path, help="Offline fixture JSON (implies no network)")
    p.add_argument(
        "--dry-run",
        action="store_true",
        help="Require --fixture; do not touch the network",
    )
    p.add_argument("--state", type=Path, default=DEFAULT_STATE)
    p.add_argument("--toolchain", type=Path, default=DEFAULT_TOOLCHAIN)
    p.add_argument("--workflows", type=Path, default=DEFAULT_WORKFLOWS)
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.dry_run and not args.fixture:
            print("deps_refresh: --dry-run requires --fixture", file=sys.stderr)
            return 1
        if args.fixture:
            fixture = load_json(args.fixture)
            if not isinstance(fixture, dict):
                raise ValueError("fixture must be a JSON object")
            report = report_from_fixture(fixture)
        else:
            report = live_report(args.state, args.toolchain, args.workflows)
    except Exception as exc:  # noqa: BLE001
        print(f"deps_refresh error: {exc}", file=sys.stderr)
        return 1

    md = render_markdown(report)
    if args.json_out:
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.markdown_out:
        args.markdown_out.write_text(md, encoding="utf-8")

    if args.json and args.markdown:
        # Prefer JSON on stdout when both requested; markdown still written via --markdown-out.
        print(json.dumps(report, indent=2))
    elif args.json:
        print(json.dumps(report, indent=2))
    elif args.markdown:
        print(md)
    else:
        print(md)

    if args.check_only or args.markdown or args.json or args.json_out or args.markdown_out:
        return 0 if report["up_to_date"] else 2
    return 0 if report["up_to_date"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
