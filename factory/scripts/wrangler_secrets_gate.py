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


def wrangler_preview_urls_disabled(
    path: Path, *, repo_root: Path | None = None
) -> list[str]:
    """Return errors unless `preview_urls` is explicitly false."""
    label = display_path(path, repo_root)
    if not path.is_file():
        return [f"{label}: missing"]
    try:
        data = json.loads(strip_jsonc(path.read_text(encoding="utf-8")))
    except json.JSONDecodeError as exc:
        return [f"{label}: invalid JSONC (cannot check preview_urls): {exc}"]
    if not isinstance(data, dict):
        return [f"{label}: root must be a mapping"]
    if data.get("preview_urls") is not False:
        return [
            f"{label}: preview_urls must be false "
            "(disable version/preview URLs; keep workers_dev until custom domain)"
        ]
    return []


_RATE_LIMIT_VAR_KEYS = (
    "RATE_LIMIT_PERIOD_SECONDS",
    "RATE_LIMIT_PER_KEY",
    "RATE_LIMIT_PER_IP",
)


def wrangler_rate_limit_bindings_aligned(
    path: Path, *, repo_root: Path | None = None
) -> list[str]:
    """Ensure Rate Limiting bindings exist and vars mirror binding simple limits."""
    label = display_path(path, repo_root)
    if not path.is_file():
        return [f"{label}: missing"]
    try:
        data = json.loads(strip_jsonc(path.read_text(encoding="utf-8")))
    except json.JSONDecodeError as exc:
        return [f"{label}: invalid JSONC (cannot check ratelimits): {exc}"]
    if not isinstance(data, dict):
        return [f"{label}: root must be a mapping"]

    errors: list[str] = []
    vars_obj = data.get("vars")
    if not isinstance(vars_obj, dict):
        return [f"{label}: vars must be a mapping with RATE_LIMIT_* keys"]
    for key in _RATE_LIMIT_VAR_KEYS:
        if key not in vars_obj:
            errors.append(f"{label}: missing vars.{key}")

    ratelimits = data.get("ratelimits")
    if not isinstance(ratelimits, list) or not ratelimits:
        errors.append(f"{label}: ratelimits must be a non-empty list")
        return errors

    by_name: dict[str, dict] = {}
    for entry in ratelimits:
        if not isinstance(entry, dict):
            errors.append(f"{label}: ratelimits entries must be mappings")
            continue
        name = entry.get("name")
        if isinstance(name, str):
            by_name[name] = entry

    for binding, var_key in (
        ("RATE_LIMITER_KEY", "RATE_LIMIT_PER_KEY"),
        ("RATE_LIMITER_IP", "RATE_LIMIT_PER_IP"),
    ):
        entry = by_name.get(binding)
        if entry is None:
            errors.append(f"{label}: missing ratelimits binding {binding!r}")
            continue
        simple = entry.get("simple")
        if not isinstance(simple, dict):
            errors.append(f"{label}: {binding} simple config missing")
            continue
        limit = simple.get("limit")
        period = simple.get("period")
        var_limit = vars_obj.get(var_key)
        var_period = vars_obj.get("RATE_LIMIT_PERIOD_SECONDS")
        if str(limit) != str(var_limit):
            errors.append(
                f"{label}: vars.{var_key}={var_limit!r} must match "
                f"{binding}.simple.limit={limit!r}"
            )
        if str(period) != str(var_period):
            errors.append(
                f"{label}: vars.RATE_LIMIT_PERIOD_SECONDS={var_period!r} must match "
                f"{binding}.simple.period={period!r}"
            )
    return errors
