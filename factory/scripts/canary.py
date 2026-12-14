#!/usr/bin/env python3
"""Daily planted-defect canary runner (verification-escape detection).

Applies one canary under factory/canaries/<name>/{defect.patch, expect.yaml}
on an ephemeral checkout (never pushes to main). Passes only when every
expected gate *fails* (defect caught). Escapes (gate stays green) and stale
patches (no longer apply) are reported for the workflow to file labeled issues.

Python 3 standard library only. Gate commands may invoke cargo / shell tools.

Exit codes:
  0 — all expected gates failed (canary caught; healthy)
  2 — verification escape (one or more expected gates stayed green)
  3 — canary stale (defect.patch does not apply)
  1 — error
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

FACTORY_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = FACTORY_ROOT.parent
DEFAULT_CANARIES = FACTORY_ROOT / "canaries"

ALLOWED_GATES = frozenset(
    {
        "cargo-test-proptest",
        "fuzz-smoke",
        "kani",
        "tla_trace",
        "lean_diff",
        "mutants",
    }
)

_KEY_RE = re.compile(r"^([A-Za-z_][\w-]*)\s*:\s*(.*)$")
_LIST_ITEM_RE = re.compile(r"^-\s+(.*)$")
_DIFF_GIT_RE = re.compile(r"^diff --git a/(.+?) b/(.+)$")


def utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def die(msg: str, code: int = 1) -> None:
    print(f"canary: error: {msg}", file=sys.stderr)
    raise SystemExit(code)


def parse_simple_yaml(text: str) -> Any:
    """Parse the canary expect.yaml subset (mappings, lists, folded scalars)."""
    lines = text.splitlines()
    i = 0
    root: dict[str, Any] = {}

    def indent_of(line: str) -> int:
        return len(line) - len(line.lstrip(" "))

    def parse_scalar(raw: str) -> Any:
        raw = raw.strip()
        if not raw:
            return ""
        if (raw.startswith('"') and raw.endswith('"')) or (
            raw.startswith("'") and raw.endswith("'")
        ):
            return raw[1:-1]
        if raw == "true":
            return True
        if raw == "false":
            return False
        if re.fullmatch(r"-?\d+", raw):
            return int(raw)
        return raw

    def read_folded(start_indent: int) -> tuple[str, int]:
        nonlocal i
        parts: list[str] = []
        while i < len(lines):
            line = lines[i]
            if not line.strip() or line.lstrip().startswith("#"):
                i += 1
                continue
            ind = indent_of(line)
            if ind <= start_indent:
                break
            if _KEY_RE.match(line.lstrip()) and ind == start_indent + 2:
                # Nested key at sibling depth of parent contents — stop.
                # Folded blocks only collect plain indented text.
                stripped = line.lstrip()
                if not stripped.startswith("-"):
                    break
            if _LIST_ITEM_RE.match(line.lstrip()) and ind <= start_indent + 2:
                break
            parts.append(line.strip())
            i += 1
        return " ".join(parts), i

    def parse_list(list_indent: int) -> list[Any]:
        nonlocal i
        items: list[Any] = []
        while i < len(lines):
            line = lines[i]
            if not line.strip() or line.lstrip().startswith("#"):
                i += 1
                continue
            ind = indent_of(line)
            if ind < list_indent:
                break
            if ind > list_indent:
                die(f"expect.yaml: unexpected indent at line {i + 1}")
            m = _LIST_ITEM_RE.match(line.lstrip())
            if not m:
                break
            rest = m.group(1)
            i += 1
            if rest.strip() in (">", "|", ">-", "|-"):
                text_val, i = read_folded(list_indent)
                items.append(text_val)
                continue
            if rest.strip() == "":
                # Nested mapping or list under the dash.
                if i < len(lines):
                    nline = lines[i]
                    if nline.strip() and not nline.lstrip().startswith("#"):
                        nind = indent_of(nline)
                        if _LIST_ITEM_RE.match(nline.lstrip()) and nind > list_indent:
                            items.append(parse_list(nind))
                            continue
                        if _KEY_RE.match(nline.lstrip()) and nind > list_indent:
                            obj: dict[str, Any] = {}
                            while i < len(lines):
                                nline = lines[i]
                                if not nline.strip() or nline.lstrip().startswith("#"):
                                    i += 1
                                    continue
                                nind = indent_of(nline)
                                if nind < list_indent + 2:
                                    break
                                if nind > list_indent + 2:
                                    die(f"expect.yaml: unexpected indent at line {i + 1}")
                                km = _KEY_RE.match(nline.lstrip())
                                if not km:
                                    break
                                key = km.group(1)
                                val = km.group(2)
                                i += 1
                                if val.strip() in (">", "|", ">-", "|-"):
                                    text_val, i = read_folded(nind)
                                    obj[key] = text_val
                                elif val.strip() == "":
                                    obj[key] = parse_value(nind + 2)
                                else:
                                    obj[key] = parse_scalar(val)
                            items.append(obj)
                            continue
                items.append({})
                continue
            # Inline scalar or inline key: value after dash
            km = _KEY_RE.match(rest)
            if km:
                obj = {}
                key = km.group(1)
                val = km.group(2)
                if val.strip() in (">", "|", ">-", "|-"):
                    text_val, i = read_folded(list_indent)
                    obj[key] = text_val
                elif val.strip() == "":
                    obj[key] = parse_value(list_indent + 2)
                else:
                    obj[key] = parse_scalar(val)
                # More keys of the same mapping item
                while i < len(lines):
                    nline = lines[i]
                    if not nline.strip() or nline.lstrip().startswith("#"):
                        i += 1
                        continue
                    nind = indent_of(nline)
                    if nind <= list_indent:
                        break
                    if nind > list_indent + 2 and not _KEY_RE.match(nline.lstrip()):
                        # continuation of previous nested value handled by parse_value
                        break
                    if nind != list_indent + 2:
                        # nested under previous key already consumed, or deeper list
                        if _LIST_ITEM_RE.match(nline.lstrip()) and nind > list_indent + 2:
                            break
                        if nind > list_indent + 2:
                            break
                    km2 = _KEY_RE.match(nline.lstrip())
                    if not km2:
                        break
                    key = km2.group(1)
                    val = km2.group(2)
                    i += 1
                    if val.strip() in (">", "|", ">-", "|-"):
                        text_val, i = read_folded(nind)
                        obj[key] = text_val
                    elif val.strip() == "":
                        obj[key] = parse_value(nind + 2)
                    else:
                        obj[key] = parse_scalar(val)
                items.append(obj)
            else:
                items.append(parse_scalar(rest))
        return items

    def parse_value(expected_indent: int) -> Any:
        nonlocal i
        while i < len(lines):
            line = lines[i]
            if not line.strip() or line.lstrip().startswith("#"):
                i += 1
                continue
            ind = indent_of(line)
            if ind < expected_indent:
                return {}
            if _LIST_ITEM_RE.match(line.lstrip()):
                return parse_list(ind)
            # Mapping
            obj: dict[str, Any] = {}
            while i < len(lines):
                line = lines[i]
                if not line.strip() or line.lstrip().startswith("#"):
                    i += 1
                    continue
                ind = indent_of(line)
                if ind < expected_indent:
                    break
                if ind > expected_indent:
                    die(f"expect.yaml: unexpected indent at line {i + 1}")
                km = _KEY_RE.match(line.lstrip())
                if not km:
                    break
                key = km.group(1)
                val = km.group(2)
                i += 1
                if val.strip() in (">", "|", ">-", "|-"):
                    text_val, i = read_folded(ind)
                    obj[key] = text_val
                elif val.strip() == "":
                    obj[key] = parse_value(ind + 2)
                else:
                    obj[key] = parse_scalar(val)
            return obj
        return {}

    while i < len(lines):
        line = lines[i]
        if not line.strip() or line.lstrip().startswith("#"):
            i += 1
            continue
        ind = indent_of(line)
        if ind != 0:
            die(f"expect.yaml: unexpected indent at line {i + 1}")
        km = _KEY_RE.match(line)
        if not km:
            die(f"expect.yaml: expected key at line {i + 1}")
        key = km.group(1)
        val = km.group(2)
        i += 1
        if val.strip() in (">", "|", ">-", "|-"):
            text_val, i = read_folded(0)
            root[key] = text_val
        elif val.strip() == "":
            root[key] = parse_value(2)
        else:
            root[key] = parse_scalar(val)
    return root


def load_expect(path: Path) -> dict[str, Any]:
    data = parse_simple_yaml(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        die(f"{path}: root must be a mapping")
    name = data.get("name")
    if not name or not isinstance(name, str):
        die(f"{path}: name required")
    gates = data.get("gates")
    if not isinstance(gates, list) or not gates:
        die(f"{path}: gates must be a non-empty list")
    for g in gates:
        if not isinstance(g, dict):
            die(f"{path}: each gate must be a mapping")
        gid = g.get("id")
        if gid not in ALLOWED_GATES:
            die(f"{path}: gate id {gid!r} not in {sorted(ALLOWED_GATES)}")
        cmd = g.get("command")
        if not isinstance(cmd, list) or not cmd or not all(
            isinstance(c, str) for c in cmd
        ):
            die(f"{path}: gate {gid}: command must be a non-empty string list")
    return data


def list_canaries(root: Path) -> list[str]:
    names: list[str] = []
    if not root.is_dir():
        return names
    for child in sorted(root.iterdir()):
        if not child.is_dir():
            continue
        if (child / "defect.patch").is_file() and (child / "expect.yaml").is_file():
            names.append(child.name)
    return names


def select_canary(
    names: list[str], explicit: str | None = None, day_index: int | None = None
) -> str:
    if not names:
        die("no canaries found under factory/canaries/")
    if explicit is not None:
        if explicit not in names:
            die(f"unknown canary {explicit!r}; have {names}")
        return explicit
    if day_index is None:
        day_index = int(datetime.now(timezone.utc).strftime("%j"))
    return names[day_index % len(names)]


def run_cmd(
    args: list[str],
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    timeout: int | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=timeout,
    )


def apply_patch(
    patch: Path, cwd: Path, check_only: bool = False
) -> subprocess.CompletedProcess[str]:
    if check_only:
        args = ["git", "apply", "--check", str(patch)]
    else:
        args = ["git", "apply", str(patch)]
    return run_cmd(args, cwd=cwd)


def patched_paths_from_patch(patch: Path) -> list[str]:
    """Return b/ paths from `diff --git a/X b/Y` headers (unique, ordered)."""
    paths: list[str] = []
    seen: set[str] = set()
    for line in patch.read_text(encoding="utf-8", errors="replace").splitlines():
        m = _DIFF_GIT_RE.match(line)
        if not m:
            continue
        path = m.group(2)
        if path not in seen:
            seen.add(path)
            paths.append(path)
    return paths


def revert_patched_files(cwd: Path, patch: Path) -> None:
    """Revert only files touched by the patch.

    Critical safety: never wipe the worktree (no clean; no checkout of '.').
    Only `git checkout --` the paths listed in the patch (`diff --git a/X b/Y` → Y).
    """
    paths = patched_paths_from_patch(patch)
    if not paths:
        return
    run_cmd(["git", "checkout", "--", *paths], cwd=cwd)


def run_gate(
    command: list[str], cwd: Path, timeout: int
) -> dict[str, Any]:
    start = time.monotonic()
    try:
        proc = run_cmd(command, cwd=cwd, timeout=timeout)
        elapsed_ms = int((time.monotonic() - start) * 1000)
        return {
            "failed": proc.returncode != 0,
            "exit_code": proc.returncode,
            "elapsed_ms": elapsed_ms,
            "stdout_tail": (proc.stdout or "")[-2000:],
            "stderr_tail": (proc.stderr or "")[-2000:],
        }
    except subprocess.TimeoutExpired as exc:
        elapsed_ms = int((time.monotonic() - start) * 1000)
        out = exc.stdout if isinstance(exc.stdout, str) else ""
        err = exc.stderr if isinstance(exc.stderr, str) else ""
        return {
            "failed": True,
            "exit_code": 124,
            "elapsed_ms": elapsed_ms,
            "stdout_tail": (out or "")[-2000:],
            "stderr_tail": (err or f"timeout after {timeout}s")[-2000:],
        }


def evaluate_canary(
    canary_dir: Path,
    cwd: Path,
    *,
    apply: bool = True,
    run_gates: bool = True,
    gate_timeout: int = 900,
    skip_gate_ids: frozenset[str] | None = None,
) -> dict[str, Any]:
    expect_path = canary_dir / "expect.yaml"
    patch_path = canary_dir / "defect.patch"
    expect = load_expect(expect_path)
    name = expect["name"]
    if name != canary_dir.name:
        die(
            f"{expect_path}: name {name!r} must match directory {canary_dir.name!r}"
        )

    report: dict[str, Any] = {
        "canary": name,
        "source": expect.get("source"),
        "description": expect.get("description"),
        "started_at": utc_now(),
        "status": "error",
        "gates": [],
        "escapes": [],
        "time_to_detect_ms": {},
        "first_detect_ms": None,
    }

    check = apply_patch(patch_path, cwd=cwd, check_only=True)
    if check.returncode != 0:
        report["status"] = "stale"
        report["stale_reason"] = (
            check.stderr or check.stdout or "git apply --check failed"
        )[-2000:]
        report["finished_at"] = utc_now()
        return report

    if not apply:
        report["status"] = "apply-ok"
        report["finished_at"] = utc_now()
        return report

    applied = apply_patch(patch_path, cwd=cwd, check_only=False)
    if applied.returncode != 0:
        report["status"] = "stale"
        report["stale_reason"] = (
            applied.stderr or applied.stdout or "git apply failed"
        )[-2000:]
        report["finished_at"] = utc_now()
        return report

    try:
        if not run_gates:
            report["status"] = "applied"
            report["finished_at"] = utc_now()
            return report

        skip = skip_gate_ids or frozenset()
        escapes: list[str] = []
        first_detect: int | None = None
        t0 = time.monotonic()

        for gate in expect["gates"]:
            gid = gate["id"]
            if gid in skip:
                report["gates"].append(
                    {
                        "id": gid,
                        "skipped": True,
                        "failed": None,
                        "elapsed_ms": 0,
                    }
                )
                continue

            result = run_gate(list(gate["command"]), cwd=cwd, timeout=gate_timeout)
            entry: dict[str, Any] = {
                "id": gid,
                "command": gate["command"],
                "skipped": False,
                "failed": result["failed"],
                "exit_code": result["exit_code"],
                "elapsed_ms": result["elapsed_ms"],
            }
            report["gates"].append(entry)

            if result["failed"]:
                detect_ms = int((time.monotonic() - t0) * 1000)
                report["time_to_detect_ms"][gid] = detect_ms
                if first_detect is None:
                    first_detect = detect_ms
            else:
                escapes.append(gid)
                entry["stdout_tail"] = result["stdout_tail"]
                entry["stderr_tail"] = result["stderr_tail"]

        report["escapes"] = escapes
        report["first_detect_ms"] = first_detect
        report["status"] = "escape" if escapes else "caught"
        report["finished_at"] = utc_now()
        return report
    finally:
        revert_patched_files(cwd, patch_path)


def render_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = [
        f"# Canary report: `{report.get('canary', 'canary')}`",
        "",
        f"- Status: **{report.get('status')}**",
        f"- Started: {report.get('started_at')}",
        f"- Finished: {report.get('finished_at')}",
    ]
    if report.get("source"):
        lines.append(f"- Source: {report['source']}")
    if report.get("first_detect_ms") is not None:
        lines.append(f"- First detect: {report['first_detect_ms']} ms")
    if report.get("stale_reason"):
        lines.extend(["", "## Stale reason", "", "```", str(report["stale_reason"]), "```"])

    gates = report.get("gates") or []
    if gates:
        lines.extend(["", "## Gates", ""])
        for g in gates:
            gid = g.get("id")
            if g.get("skipped"):
                lines.append(f"- `{gid}`: skipped")
                continue
            verdict = "FAILED (caught)" if g.get("failed") else "PASSED (escape)"
            lines.append(
                f"- `{gid}`: {verdict} in {g.get('elapsed_ms')} ms "
                f"(exit {g.get('exit_code')})"
            )

    if report.get("escapes"):
        lines.extend(["", "## Escapes", ""])
        for gid in report["escapes"]:
            lines.append(f"- `{gid}`")

    ttd = report.get("time_to_detect_ms") or {}
    if ttd:
        lines.extend(["", "## Time to detect", ""])
        for gid, ms in ttd.items():
            lines.append(f"- `{gid}`: {ms} ms")

    lines.append("")
    return "\n".join(lines)


def write_issue_bodies(
    report: dict[str, Any],
    out_dir: Path,
    run_url: str,
    sha: str,
) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    name = report["canary"]
    status = report["status"]

    if status == "escape":
        parts = [
            "## Goal",
            "",
            (
                f"Verification escape: canary `{name}` planted a known defect, "
                "but one or more expected gates stayed green. Strengthen detection "
                "in code, tests, or harnesses — **do not** weaken specs/theorems/gates."
            ),
            "",
            "### Escaped gates",
            "",
        ]
        for g in report.get("escapes") or []:
            parts.append(f"- `{g}`")
        parts.extend(
            [
                "",
                f"- Workflow run: {run_url}",
                f"- Commit: `{sha}`",
                f"- First detect (other gates): {report.get('first_detect_ms')} ms",
                "",
                "---",
                "",
                render_markdown(report),
            ]
        )
        body = "\n".join(parts)
        (out_dir / "verification-escape.md").write_text(body, encoding="utf-8")
        (out_dir / "verification-escape.title").write_text(
            f"[verification-escape] canary `{name}` not caught",
            encoding="utf-8",
        )

    if status == "stale":
        parts = [
            "## Goal",
            "",
            (
                f"Canary `{name}` defect.patch no longer applies on main. Refresh "
                "the patch against current code (same defect class) so the daily "
                "canary keeps measuring gate coverage."
            ),
            "",
            f"- Workflow run: {run_url}",
            f"- Commit: `{sha}`",
            "",
            "---",
            "",
            render_markdown(report),
        ]
        body = "\n".join(parts)
        (out_dir / "canary-stale.md").write_text(body, encoding="utf-8")
        (out_dir / "canary-stale.title").write_text(
            f"[canary-stale] canary `{name}` patch no longer applies",
            encoding="utf-8",
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--canaries-root", type=Path, default=DEFAULT_CANARIES)
    parser.add_argument("--repo-root", type=Path, default=REPO_ROOT)
    parser.add_argument("--name", help="Explicit canary directory name")
    parser.add_argument(
        "--day-index",
        type=int,
        default=None,
        help="Override day-of-year rotation index",
    )
    parser.add_argument(
        "--list", action="store_true", help="List canary names and exit 0"
    )
    parser.add_argument(
        "--check-apply",
        action="store_true",
        help="Only verify all (or --name) patches apply; no gate runs",
    )
    parser.add_argument(
        "--fixture-report",
        type=Path,
        help="Load a JSON report fixture instead of running (offline tests)",
    )
    parser.add_argument("--json-out", type=Path)
    parser.add_argument("--markdown-out", type=Path)
    parser.add_argument("--issue-body-dir", type=Path)
    parser.add_argument("--run-url", default="")
    parser.add_argument("--sha", default="")
    parser.add_argument("--gate-timeout", type=int, default=900)
    parser.add_argument(
        "--skip-gates",
        default="",
        help="Comma-separated gate ids to skip (CI budget / offline)",
    )
    parser.add_argument(
        "--dry-run-select",
        action="store_true",
        help="Print selected canary name and exit 0",
    )
    args = parser.parse_args(argv)

    if args.fixture_report:
        report = json.loads(args.fixture_report.read_text(encoding="utf-8"))
        md = render_markdown(report)
        if args.json_out:
            args.json_out.write_text(
                json.dumps(report, indent=2) + "\n", encoding="utf-8"
            )
        if args.markdown_out:
            args.markdown_out.write_text(md, encoding="utf-8")
        if args.issue_body_dir:
            write_issue_bodies(
                report,
                args.issue_body_dir,
                args.run_url or "(fixture)",
                args.sha or "(fixture)",
            )
        status = report.get("status")
        if status == "caught":
            return 0
        if status == "escape":
            return 2
        if status == "stale":
            return 3
        return 1

    names = list_canaries(args.canaries_root)
    if args.list:
        for n in names:
            print(n)
        return 0

    selected = select_canary(names, args.name, args.day_index)
    if args.dry_run_select:
        print(selected)
        return 0

    skip = frozenset(x.strip() for x in args.skip_gates.split(",") if x.strip())

    if args.check_apply:
        stale: list[str] = []
        targets = [selected] if args.name else names
        for n in targets:
            cdir = args.canaries_root / n
            load_expect(cdir / "expect.yaml")
            check = apply_patch(
                cdir / "defect.patch", cwd=args.repo_root, check_only=True
            )
            if check.returncode != 0:
                stale.append(n)
                print(f"STALE {n}", file=sys.stderr)
            else:
                print(f"OK {n}")
        return 3 if stale else 0

    report = evaluate_canary(
        args.canaries_root / selected,
        cwd=args.repo_root,
        apply=True,
        run_gates=True,
        gate_timeout=args.gate_timeout,
        skip_gate_ids=skip,
    )
    md = render_markdown(report)
    print(md)

    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(
            json.dumps(report, indent=2) + "\n", encoding="utf-8"
        )
    if args.markdown_out:
        args.markdown_out.parent.mkdir(parents=True, exist_ok=True)
        args.markdown_out.write_text(md, encoding="utf-8")
    if args.issue_body_dir:
        write_issue_bodies(
            report,
            args.issue_body_dir,
            args.run_url or os.environ.get("RUN_URL", ""),
            args.sha or os.environ.get("SHA", ""),
        )

    if report["status"] == "caught":
        return 0
    if report["status"] == "escape":
        return 2
    if report["status"] == "stale":
        return 3
    return 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except BrokenPipeError:
        sys.exit(0)
