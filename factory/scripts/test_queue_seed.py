#!/usr/bin/env python3
"""Offline unit tests for scripts/queue_seed.py (stdlib unittest)."""

from __future__ import annotations

import json
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "queue_seed.py"
FIXTURES = ROOT / "scripts" / "fixtures"

# Import the module under test without requiring installation.
sys.path.insert(0, str(ROOT / "scripts"))
import queue_seed  # noqa: E402


def run_cli(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        cwd=str(ROOT.parent),
        capture_output=True,
        text=True,
        check=False,
    )


class TestFallbackPath(unittest.TestCase):
    def test_fallback_path_non_empty_and_ordered(self) -> None:
        self.assertTrue(queue_seed.FALLBACK_PATH)
        self.assertEqual(
            queue_seed.FALLBACK_PATH,
            ["upstream-sync", "foreman-refactor", "promote-log-error"],
        )

    def test_cli_print_fallback_path(self) -> None:
        proc = run_cli(["--print-fallback-path"])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(json.loads(proc.stdout), queue_seed.FALLBACK_PATH)


class TestExpectedNoise(unittest.TestCase):
    def test_auth_reject_401(self) -> None:
        issue = {
            "number": 1,
            "labels": ["log-error", "warning", "no-auto"],
            "body": '{"event":"auth_reject","route":"/validate","status":401}',
        }
        self.assertTrue(queue_seed.is_expected_noise(issue))

    def test_access_reject_403_root_and_ui(self) -> None:
        for route in ("/", "/ui"):
            issue = {
                "number": 2,
                "labels": ["log-error", "warning", "no-auto"],
                "body": (
                    f'{{"event":"access_reject","route":"{route}","status":403}}'
                ),
            }
            self.assertTrue(queue_seed.is_expected_noise(issue), route)

    def test_probe_404_routes(self) -> None:
        for route in sorted(queue_seed.PROBE_404_ROUTES):
            issue = {
                "number": 3,
                "labels": ["log-error", "warning", "no-auto"],
                "body": (
                    f'- Route: {route}\n{{"event":"not_found","route":"{route}",'
                    f'"status":404}}'
                ),
            }
            self.assertTrue(queue_seed.is_expected_noise(issue), route)

    def test_get_options_chat_route_404(self) -> None:
        issue = {
            "number": 4,
            "title": "log-error: GET /v1/chat/completions",
            "labels": ["log-error", "warning", "no-auto"],
            "body": (
                '- Route: /v1/chat/completions\n'
                '{"event":"not_found","route":"/v1/chat/completions","status":404}'
            ),
        }
        self.assertTrue(queue_seed.is_expected_noise(issue))

    def test_provider_misconfigured_503(self) -> None:
        issue = {
            "number": 5,
            "labels": ["log-error", "error", "no-auto"],
            "body": (
                "- Severity: error\n"
                '{"event":"provider_misconfigured","status":503,'
                '"route":"/v1/chat/completions"}'
            ),
        }
        self.assertTrue(queue_seed.is_expected_noise(issue))

    def test_real_500_is_not_noise(self) -> None:
        issue = {
            "number": 6,
            "labels": ["log-error", "error", "no-auto"],
            "body": (
                "fingerprint: abc\n- Severity: error\n"
                '{"event":"handler_panic","route":"/v1/chat/completions","status":500}'
            ),
        }
        self.assertFalse(queue_seed.is_expected_noise(issue))


class TestPlanSeedActions(unittest.TestCase):
    def test_not_empty_skips_seed(self) -> None:
        state = json.loads(
            (FIXTURES / "queue_seed_not_empty.json").read_text(encoding="utf-8")
        )
        plan = queue_seed.plan_seed_actions(state)
        self.assertFalse(plan["seed"])
        self.assertEqual(plan["actions"], [])
        self.assertIn("eligible", plan["reason"])

    def test_upstream_preferred(self) -> None:
        state = json.loads(
            (FIXTURES / "queue_seed_empty_upstream.json").read_text(encoding="utf-8")
        )
        plan = queue_seed.plan_seed_actions(state)
        self.assertTrue(plan["seed"])
        self.assertEqual(len(plan["actions"]), 1)
        self.assertEqual(plan["actions"][0]["kind"], "upstream-sync")
        self.assertEqual(plan["actions"][0]["count"], 2)
        kinds = {s["kind"] for s in plan["skipped"]}
        self.assertIn("foreman-refactor", kinds)
        self.assertIn("promote-log-error", kinds)

    def test_refactor_when_no_upstream(self) -> None:
        state = json.loads(
            (FIXTURES / "queue_seed_empty_refactor.json").read_text(encoding="utf-8")
        )
        plan = queue_seed.plan_seed_actions(state)
        self.assertTrue(plan["seed"])
        self.assertEqual([a["kind"] for a in plan["actions"]], ["foreman-refactor"])
        # provider_misconfigured candidate must stay skipped as expected noise.
        noise_skips = [
            s
            for s in plan["skipped"]
            if s.get("kind") == "promote-log-error" and s.get("issue") == 129
        ]
        self.assertTrue(noise_skips)

    def test_promote_oldest_errors_after_dedupe(self) -> None:
        state = json.loads(
            (FIXTURES / "queue_seed_promote_errors.json").read_text(encoding="utf-8")
        )
        plan = queue_seed.plan_seed_actions(state)
        self.assertTrue(plan["seed"])
        promoted = [a for a in plan["actions"] if a["kind"] == "promote-log-error"]
        self.assertEqual([a["issue"] for a in promoted], [128, 131])
        self.assertLessEqual(len(plan["actions"]), state["max_seed"])

    def test_never_two_open_refactors(self) -> None:
        state = {
            "eligible_issue_count": 0,
            "max_seed": 5,
            "open_refactor_count": 1,
            "upstream": {"updates_available": False},
            "log_error_candidates": [],
        }
        plan = queue_seed.plan_seed_actions(state)
        self.assertEqual(plan["actions"], [])
        self.assertTrue(
            any(
                s.get("kind") == "foreman-refactor" and "second" in s.get("reason", "")
                for s in plan["skipped"]
            )
        )

    def test_cap_at_max_seed(self) -> None:
        candidates = []
        for i in range(10):
            candidates.append(
                {
                    "number": 200 + i,
                    "created_at": f"2026-12-14T{i:02d}:00:00Z",
                    "labels": ["log-error", "error", "no-auto"],
                    "title": f"log-error: boom {i}",
                    "body": (
                        f"fingerprint: fp{i:04d}\n- Severity: error\n"
                        f'{{"event":"handler_panic","status":500,"route":"/v1/x"}}'
                    ),
                }
            )
        plan = queue_seed.plan_seed_actions(
            {
                "eligible_issue_count": 0,
                "max_seed": 5,
                "open_refactor_count": 1,
                "upstream": {"updates_available": False},
                "log_error_candidates": candidates,
            }
        )
        self.assertEqual(len(plan["actions"]), 5)
        self.assertEqual(plan["cap"], 5)

    def test_cli_fixture_json(self) -> None:
        proc = run_cli(
            [
                "--fixture",
                str(FIXTURES / "queue_seed_promote_errors.json"),
                "--json",
            ]
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        plan = json.loads(proc.stdout)
        self.assertEqual(
            [a["issue"] for a in plan["actions"]],
            [128, 131],
        )


if __name__ == "__main__":
    unittest.main()
