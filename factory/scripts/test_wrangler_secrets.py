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
wrangler_preview_urls_disabled = _gate.wrangler_preview_urls_disabled
wrangler_rate_limit_bindings_aligned = _gate.wrangler_rate_limit_bindings_aligned
wrangler_observability_errors = _gate.wrangler_observability_errors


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
        for key in (
            "ENVIRONMENT",
            "LOG_LEVEL",
            "WORKERS_DEV",
            "COMPAT_DATE",
            "RATE_LIMIT_PERIOD_SECONDS",
            "RATE_LIMIT_PER_KEY",
            "RATE_LIMIT_PER_IP",
        ):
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


class PreviewUrlsGateTests(unittest.TestCase):
    def test_preview_urls_false_ok(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                '{"name": "x", "preview_urls": false, "workers_dev": true}\n',
                encoding="utf-8",
            )
            self.assertEqual(wrangler_preview_urls_disabled(path), [])

    def test_preview_urls_missing_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text('{"name": "x", "workers_dev": true}\n', encoding="utf-8")
            errs = wrangler_preview_urls_disabled(path)
            self.assertEqual(len(errs), 1)
            self.assertIn("preview_urls", errs[0])

    def test_preview_urls_true_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text('{"name": "x", "preview_urls": true}\n', encoding="utf-8")
            errs = wrangler_preview_urls_disabled(path)
            self.assertEqual(len(errs), 1)


_ALIGNED_WRANGLER = """{
  "preview_urls": false,
  "vars": {
    "RATE_LIMIT_PERIOD_SECONDS": "60",
    "RATE_LIMIT_PER_KEY": "60",
    "RATE_LIMIT_PER_IP": "120"
  },
  "ratelimits": [
    {"name": "RATE_LIMITER_KEY", "namespace_id": "1001", "simple": {"limit": 60, "period": 60}},
    {"name": "RATE_LIMITER_IP", "namespace_id": "1002", "simple": {"limit": 120, "period": 60}}
  ]
}
"""


class RateLimitAlignmentGateTests(unittest.TestCase):
    def test_aligned_ok(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(_ALIGNED_WRANGLER, encoding="utf-8")
            self.assertEqual(wrangler_rate_limit_bindings_aligned(path), [])

    def test_drift_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                _ALIGNED_WRANGLER.replace('"RATE_LIMIT_PER_KEY": "60"', '"RATE_LIMIT_PER_KEY": "99"'),
                encoding="utf-8",
            )
            errs = wrangler_rate_limit_bindings_aligned(path)
            self.assertTrue(any("RATE_LIMIT_PER_KEY" in e for e in errs))



class WranglerObservabilityGateTests(unittest.TestCase):
    def test_enabled_logs_and_traces_ok(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                """
                {
                  "name": "x",
                  "observability": {
                    "enabled": true,
                    "head_sampling_rate": 1,
                    "logs": { "enabled": true, "head_sampling_rate": 1 },
                    "traces": { "enabled": true, "head_sampling_rate": 1 }
                  }
                }
                """,
                encoding="utf-8",
            )
            self.assertEqual(wrangler_observability_errors(path), [])

    def test_missing_observability_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text('{"name": "x"}\n', encoding="utf-8")
            errs = wrangler_observability_errors(path)
            self.assertTrue(errs)
            self.assertIn("observability block required", errs[0])

    def test_traces_disabled_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                """
                {
                  "observability": {
                    "enabled": true,
                    "head_sampling_rate": 1,
                    "logs": { "enabled": true },
                    "traces": { "enabled": false }
                  }
                }
                """,
                encoding="utf-8",
            )
            errs = wrangler_observability_errors(path)
            self.assertTrue(any("traces.enabled" in e for e in errs))

    def test_zero_sampling_rate_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                """
                {
                  "observability": {
                    "enabled": true,
                    "head_sampling_rate": 0,
                    "logs": { "enabled": true },
                    "traces": { "enabled": true }
                  }
                }
                """,
                encoding="utf-8",
            )
            errs = wrangler_observability_errors(path)
            self.assertTrue(any("head_sampling_rate" in e for e in errs))

    def test_missing_sampling_rate_flagged(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "wrangler.jsonc"
            path.write_text(
                """
                {
                  "observability": {
                    "enabled": true,
                    "logs": { "enabled": true },
                    "traces": { "enabled": true }
                  }
                }
                """,
                encoding="utf-8",
            )
            errs = wrangler_observability_errors(path)
            self.assertTrue(any("head_sampling_rate" in e for e in errs))


if __name__ == "__main__":
    unittest.main()
