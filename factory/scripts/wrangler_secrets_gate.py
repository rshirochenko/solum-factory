#!/usr/bin/env python3
"""Stdlib-only gate: reject secret-looking keys under wrangler `vars`."""

from __future__ import annotations

import json
import re
from pathlib import Path

WRANGLER_SECRET_VAR_RE = re.compile(
    r"(?i)(^|_)(api[_-]?key|secret|password|passwd|token|private[_-]?key|"
    r"credential|authorization|auth[_-]?token)(_|$)"
)


def strip_jsonc(text: str) -> str:
    """Remove // and /* */ comments from JSONC for stdlib json.loads."""
    out: list[str] = []
    i = 0
    n = len(text)
    in_string = False
    escape = False
    while i < n:
        ch = text[i]
        if in_string:
            out.append(ch)
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_string = False
            i += 1
            continue
        if ch == '"':
            in_string = True
            out.append(ch)
            i += 1
            continue
        if ch == "/" and i + 1 < n:
            nxt = text[i + 1]
            if nxt == "/":
                i += 2
                while i < n and text[i] not in "\r\n":
                    i += 1
                continue
            if nxt == "*":
                i += 2
                while i + 1 < n and not (text[i] == "*" and text[i + 1] == "/"):
                    i += 1
                i = min(i + 2, n)
                continue
        out.append(ch)
        i += 1
    return "".join(out)


def display_path(path: Path, repo_root: Path | None = None) -> str:
    if repo_root is not None:
        try:
            return str(path.relative_to(repo_root))
        except ValueError:
            pass
    return str(path)


def wrangler_secret_looking_vars(
    path: Path, *, repo_root: Path | None = None
) -> list[str]:
    """Return errors for secret-looking keys under wrangler `vars`, if any."""
    label = display_path(path, repo_root)
    if not path.is_file():
        return [f"{label}: missing"]
    try:
        data = json.loads(strip_jsonc(path.read_text(encoding="utf-8")))
    except json.JSONDecodeError as exc:
        return [f"{label}: invalid JSONC (cannot check vars): {exc}"]
    if not isinstance(data, dict):
        return []
    vars_obj = data.get("vars")
    if vars_obj is None:
        return []
    if not isinstance(vars_obj, dict):
        return [f"{label}: vars must be a mapping"]
    bad: list[str] = []
    for key in vars_obj:
        if WRANGLER_SECRET_VAR_RE.search(str(key)):
            bad.append(
                f"{label}: secret-looking vars key {key!r} "
                "(use `wrangler secret put`, never vars)"
            )
    return bad
