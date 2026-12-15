#!/usr/bin/env python3
"""Offline unit tests for factory/scripts/canary.py (stdlib only)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

FACTORY_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = FACTORY_ROOT.parent
SCRIPT = FACTORY_ROOT / "scripts" / "canary.py"
CANARIES = FACTORY_ROOT / "canaries"
FIXTURES = FACTORY_ROOT / "scripts" / "fixtures"

sys.path.insert(0, str(FACTORY_ROOT / "scripts"))
import canary  # noqa: E402


class CanaryYamlTests(unittest.TestCase):
    def test_parse_expect_seed_canaries(self) -> None:
        names = canary.list_canaries(CANARIES)
        self.assertEqual(len(names), 8)
        for name in names:
            data = canary.load_expect(CANARIES / name / "expect.yaml")
            self.assertEqual(data["name"], name)
            self.assertTrue(data["gates"])
            for g in data["gates"]:
                self.assertIn(g["id"], canary.ALLOWED_GATES)
                self.assertIsInstance(g["command"], list)

    def test_select_rotation(self) -> None:
        names = ["a", "b", "c"]
        self.assertEqual(canary.select_canary(names, day_index=0), "a")
        self.assertEqual(canary.select_canary(names, day_index=1), "b")
        self.assertEqual(canary.select_canary(names, day_index=3), "a")
        self.assertEqual(canary.select_canary(names, explicit="b"), "b")


class CanaryFixtureTests(unittest.TestCase):
    def _run(self, extra: list[str]) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *extra],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            check=False,
        )

    def test_fixture_caught_exit_0(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            proc = self._run(
                [
                    "--fixture-report",
                    str(FIXTURES / "canary_caught.json"),
                    "--json-out",
                    str(out / "r.json"),
                    "--markdown-out",
                    str(out / "r.md"),
                ]
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads((out / "r.json").read_text(encoding="utf-8"))
            self.assertEqual(data["status"], "caught")
            self.assertIn("caught", (out / "r.md").read_text(encoding="utf-8").lower())

    def test_fixture_escape_writes_issue_body(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            issues = out / "issues"
            proc = self._run(
                [
                    "--fixture-report",
                    str(FIXTURES / "canary_escape.json"),
                    "--issue-body-dir",
                    str(issues),
                    "--run-url",
                    "https://example.test/run/1",
                    "--sha",
                    "deadbeef",
                ]
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            body = (issues / "verification-escape.md").read_text(encoding="utf-8")
            self.assertIn("verification escape", body.lower())
            self.assertIn("lean_diff", body)
            self.assertIn("hmm-alpha-oob", body)
            title = (issues / "verification-escape.title").read_text(encoding="utf-8")
            self.assertIn("hmm-alpha-oob", title)

    def test_fixture_stale_writes_issue_body(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            issues = out / "issues"
            proc = self._run(
                [
                    "--fixture-report",
                    str(FIXTURES / "canary_stale.json"),
                    "--issue-body-dir",
                    str(issues),
                ]
            )
            self.assertEqual(proc.returncode, 3, proc.stderr)
            body = (issues / "canary-stale.md").read_text(encoding="utf-8")
            self.assertIn("session-pin-lww-race", body)
            self.assertIn("no longer applies", body.lower())

    def test_list_and_check_apply(self) -> None:
        proc = self._run(["--list"])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        listed = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
        self.assertEqual(len(listed), 8)
        proc2 = self._run(["--check-apply"])
        self.assertEqual(proc2.returncode, 0, proc2.stderr)
        self.assertIn("OK utf8-fingerprint-panic", proc2.stdout)

    def test_dry_run_select(self) -> None:
        proc = self._run(["--day-index", "0", "--dry-run-select"])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        name = proc.stdout.strip()
        self.assertTrue((CANARIES / name).is_dir())


class CanaryIssueDedupeHelpers(unittest.TestCase):
    def test_render_markdown_escape(self) -> None:
        report = json.loads(
            (FIXTURES / "canary_escape.json").read_text(encoding="utf-8")
        )
        md = canary.render_markdown(report)
        self.assertIn("escape", md.lower())
        self.assertIn("lean_diff", md)

    def test_revert_only_patched_paths(self) -> None:
        """Safety: revert must never use git clean or checkout -- ."""
        src = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("def revert_patched_files", src)
        self.assertNotIn("git clean", src)
        self.assertNotIn('"git", "clean"', src)
        self.assertNotIn("('git', 'clean'", src)
        # Must not checkout the whole tree.
        self.assertNotIn('"checkout", "--", "."', src)
        self.assertNotIn("('git', 'checkout', '--', '.')", src)
        paths = canary.patched_paths_from_patch(
            CANARIES / "budget-overspend" / "defect.patch"
        )
        self.assertEqual(
            paths,
            [
                "backend/crates/router-core/src/catalog/pricing.rs",
                "backend/crates/router-serving/src/cost_gate.rs",
            ],
        )


if __name__ == "__main__":
    unittest.main()
