#!/usr/bin/env python3
"""Offline unit tests for scripts/wrangler_secrets_gate.py (stdlib unittest)."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path


def _load_gate():
    gate_path = Path(__file__).resolve().parent / "wrangler_secrets_gate.py"
    spec = importlib.util.spec_from_file_location("wrangler_secrets_gate", gate_path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {gate_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_gate = _load_gate()
WRANGLER_SECRET_VAR_RE = _gate.WRANGLER_SECRET_VAR_RE
strip_jsonc = _gate.strip_jsonc
wrangler_secret_looking_vars = _gate.wrangler_secret_looking_vars


class StripJsoncTests(unittest.TestCase):
    def test_strips_line_and_block_comments(self) -> None:
        raw = '{\n  // line\n  "a": 1, /* block */\n  "b": "http://x"\n}\n'
        parsed = strip_jsonc(raw)
        self.assertIn('"a": 1', parsed)
        self.assertIn('"b": "http://x"', parsed)
        self.assertNotIn("// line", parsed)
        self.assertNotIn("/* block */", parsed)


class SecretVarRegexTests(unittest.TestCase):
    def test_matches_secret_keys(self) -> None:
        for key in (
            "ROUTER_API_KEY",
            "OPENAI_API_KEY",
            "ADMIN_PASSWORD",
            "CLOUDFLARE_API_TOKEN",
            "my_secret",
            "auth_token",
        ):
            self.assertIsNotNone(WRANGLER_SECRET_VAR_RE.search(key), key)

    def test_allows_non_secret_keys(self) -> None:
        for key in ("ENVIRONMENT", "LOG_LEVEL", "WORKERS_DEV", "COMPAT_DATE"):
            self.assertIsNone(WRANGLER_SECRET_VAR_RE.search(key), key)


class WranglerVarsGateTests(unittest.TestCase):
    def test_clean_config_ok(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                '{\n  // comment\n  "name": "x",\n  "vars": { "ENVIRONMENT": "prod" }\n}\n',
                encoding="utf-8",
            )
            self.assertEqual(wrangler_secret_looking_vars(path), [])

    def test_secret_var_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                '{\n  "vars": { "ROUTER_API_KEY": "nope", "ENVIRONMENT": "prod" }\n}\n',
                encoding="utf-8",
            )
            errs = wrangler_secret_looking_vars(path)
            self.assertEqual(len(errs), 1)
            self.assertIn("ROUTER_API_KEY", errs[0])

    def test_missing_vars_ok(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text('{"name": "x"}\n', encoding="utf-8")
            self.assertEqual(wrangler_secret_looking_vars(path), [])


if __name__ == "__main__":
    unittest.main()
