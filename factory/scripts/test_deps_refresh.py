#!/usr/bin/env python3
"""Offline unit tests for scripts/deps_refresh.py (stdlib unittest)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "deps_refresh.py"
FIXTURE_CURRENT = ROOT / "scripts" / "fixtures" / "deps_refresh_current.json"
FIXTURE_OUTDATED = ROOT / "scripts" / "fixtures" / "deps_refresh_outdated.json"
STATE = ROOT / ".factory" / "upstream-sync.json"
TOOLCHAIN = ROOT.parent / "rust-toolchain.toml"
WORKFLOWS = ROOT.parent / ".github" / "workflows"


def run_checker(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        cwd=str(ROOT.parent),
        capture_output=True,
        text=True,
        check=False,
    )


class TestDepsRefreshOffline(unittest.TestCase):
    def test_dry_run_requires_fixture(self) -> None:
        proc = run_checker(["--dry-run", "--check-only"])
        self.assertEqual(proc.returncode, 1)
        self.assertIn("fixture", proc.stderr.lower())

    def test_current_fixture_exits_0(self) -> None:
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_CURRENT),
                "--check-only",
                "--json",
            ]
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertTrue(report["up_to_date"])
        self.assertEqual(report["update_count"], 0)
        self.assertEqual(report["source"], "fixture")

    def test_outdated_fixture_exits_2(self) -> None:
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_OUTDATED),
                "--check-only",
                "--json",
            ]
        )
        self.assertEqual(proc.returncode, 2, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertFalse(report["up_to_date"])
        self.assertGreater(report["update_count"], 0)
        crates = report["sections"]["crates"]
        self.assertTrue(any(c["name"] == "axum" and c["kind"] == "major" for c in crates))
        self.assertTrue(report["sections"]["toolchain"]["outdated"])
        self.assertTrue(report["sections"]["wrangler"]["outdated"])
        self.assertTrue(report["sections"]["upstream"]["outdated"])
        self.assertTrue(any(a["action"] == "actions/checkout" for a in report["sections"]["actions"]))

    def test_markdown_lists_sections(self) -> None:
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_OUTDATED),
                "--markdown",
                "--check-only",
            ]
        )
        self.assertEqual(proc.returncode, 2, proc.stderr)
        body = proc.stdout
        for needle in (
            "### Crates",
            "### Rust toolchain",
            "### GitHub Actions",
            "### Wrangler",
            "### Upstream",
            "`axum`",
            "deps-refresh",
        ):
            self.assertIn(needle, body)

    def test_json_out_and_markdown_out(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            json_out = tmp_path / "report.json"
            md_out = tmp_path / "report.md"
            proc = run_checker(
                [
                    "--dry-run",
                    "--fixture",
                    str(FIXTURE_OUTDATED),
                    "--check-only",
                    "--json-out",
                    str(json_out),
                    "--markdown-out",
                    str(md_out),
                ]
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            report = json.loads(json_out.read_text(encoding="utf-8"))
            self.assertFalse(report["up_to_date"])
            self.assertIn("Dependency freshness report", md_out.read_text(encoding="utf-8"))


class TestOutdatedJsonShapes(unittest.TestCase):
    def test_ndjson_and_removed(self) -> None:
        sys.path.insert(0, str(ROOT / "scripts"))
        import deps_refresh  # type: ignore

        sample = (
            '{"crate_name":"a","workspace_dependencies":['
            '{"name":"tower-http","project":"0.6.11","compat":"---","latest":"0.7.1"}],'
            '"dependencies":[]}\n'
            '{"crate_name":"b","workspace_dependencies":[],"dependencies":['
            '{"name":"gone","project":"1.0.0","latest":"Removed"}]}\n'
        )
        rows = deps_refresh.parse_outdated_stdout(sample)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["name"], "tower-http")
        self.assertEqual(rows[0]["kind"], "major")  # 0.x minor bump


class TestRepoPinsPresent(unittest.TestCase):
    def test_toolchain_and_state_exist(self) -> None:
        self.assertTrue(TOOLCHAIN.is_file())
        self.assertTrue(STATE.is_file())
        self.assertTrue(WORKFLOWS.is_dir())
        state = json.loads(STATE.read_text(encoding="utf-8"))
        self.assertEqual(state["upstream_repo"], "weave-os/router")
        self.assertTrue(state.get("last_synced_tag"))

    def test_collect_action_pins_from_repo(self) -> None:
        # Import helpers without network.
        sys.path.insert(0, str(ROOT / "scripts"))
        import deps_refresh  # type: ignore

        pins = deps_refresh.collect_action_pins(WORKFLOWS)
        self.assertIn("actions/checkout", pins)
        self.assertTrue(pins["actions/checkout"].startswith("v"))
        wr = deps_refresh.find_wrangler_pin(ROOT.parent)
        self.assertTrue(wr)


if __name__ == "__main__":
    unittest.main()
