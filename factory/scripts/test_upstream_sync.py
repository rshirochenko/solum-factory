#!/usr/bin/env python3
"""Offline unit tests for scripts/check_upstream_releases.py (stdlib unittest)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "check_upstream_releases.py"
STATE = ROOT / ".factory" / "upstream-sync.json"
FIXTURE_AHEAD = ROOT / "scripts" / "fixtures" / "upstream_ahead.json"
FIXTURE_CURRENT = ROOT / "scripts" / "fixtures" / "upstream_current.json"
FIXTURE_MESSAGE_ONLY = ROOT / "scripts" / "fixtures" / "upstream_commits_message_only.json"


def run_checker(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
        check=False,
    )


class TestUpstreamSyncState(unittest.TestCase):
    def test_state_file_schema(self) -> None:
        data = json.loads(STATE.read_text(encoding="utf-8"))
        self.assertEqual(data["schema_version"], 1)
        self.assertEqual(data["upstream_repo"], "weave-os/router")
        self.assertEqual(data["default_branch"], "main")
        self.assertTrue(data["last_synced_sha"])
        self.assertIn("mirror_rules", data)
        self.assertIn("include", data["mirror_rules"])
        self.assertIn("exclude", data["mirror_rules"])
        self.assertIn("crate_map", data["mirror_rules"])
        for crate in (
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
        ):
            self.assertIn(crate, data["mirror_rules"]["crate_map"])


class TestCheckUpstreamReleasesOffline(unittest.TestCase):
    def test_dry_run_requires_fixture(self) -> None:
        proc = run_checker(["--dry-run", "--check-only"])
        self.assertEqual(proc.returncode, 1)
        self.assertIn("fixture", proc.stderr.lower())

    def test_up_to_date_fixture_check_only(self) -> None:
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

    def test_ahead_fixture_exits_2(self) -> None:
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_AHEAD),
                "--check-only",
                "--json",
            ]
        )
        self.assertEqual(proc.returncode, 2, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertFalse(report["up_to_date"])
        self.assertGreater(report["update_count"], 0)
        # Newer router-* tags expand into commits for actionable tickets.
        self.assertEqual(report["mode"], "tag-commits")
        self.assertTrue(any(u.get("kind") == "commit" for u in report["updates"]))

    def test_ahead_always_ok(self) -> None:
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_AHEAD),
                "--check-only",
                "--always-ok",
                "--markdown",
            ]
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("Upstream sync report", proc.stdout)
        self.assertIn("Ticket-by-ticket", proc.stdout)

    def test_commit_categorization_via_commits_mode(self) -> None:
        # State with tag matching newest tag so we fall through to commits.
        state = json.loads(STATE.read_text(encoding="utf-8"))
        state["last_synced_tag"] = "router-v0.2.47"
        with tempfile.TemporaryDirectory() as tmp:
            state_path = Path(tmp) / "state.json"
            state_path.write_text(json.dumps(state), encoding="utf-8")
            proc = run_checker(
                [
                    "--state",
                    str(state_path),
                    "--dry-run",
                    "--fixture",
                    str(FIXTURE_AHEAD),
                    "--json",
                    "--always-ok",
                ]
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            report = json.loads(proc.stdout)
            self.assertEqual(report["mode"], "commits")
            names = [u["name"] for u in report["updates"]]
            self.assertTrue(any("SSE" in n or "sse" in n.lower() for n in names))
            # Frontend-only change should be gate-flagged
            frontend = [u for u in report["updates"] if "Next.js" in (u.get("name") or "")]
            self.assertEqual(len(frontend), 1)
            self.assertIn(frontend[0]["gate_flag"], ("excluded", "mixed"))
            # Translate commit maps to router-translate
            translate = [u for u in report["updates"] if "translate" in (u.get("name") or "").lower()]
            self.assertEqual(translate[0]["crates"][0], "router-translate")
            # Tickets skip pure excluded items
            titles = [t["title"] for t in report["tickets"]]
            self.assertTrue(any("watermark" in t.lower() for t in titles))
            self.assertFalse(any("Next.js" in t for t in titles))

    def test_message_only_commits_match_live_list_shape(self) -> None:
        """GitHub commit *list* payloads omit files — fixtures must cover that."""
        proc = run_checker(
            [
                "--dry-run",
                "--fixture",
                str(FIXTURE_MESSAGE_ONLY),
                "--json",
                "--always-ok",
            ]
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["mode"], "commits")
        updates = {u["name"]: u for u in report["updates"]}
        dash = updates["fix: tweak dashboard layout for Next.js admin"]
        self.assertEqual(dash["gate_flag"], "excluded")
        self.assertEqual(dash["files"], [])
        translate = updates["feat(translate): anthropic tool schema parity"]
        self.assertEqual(translate["crates"][0], "router-translate")
        sse = updates["feat(proxy): improve SSE prelude commit framing"]
        self.assertIn("router-sse", sse["crates"])
        titles = [t["title"] for t in report["tickets"]]
        self.assertFalse(any("dashboard" in t.lower() or "Next.js" in t for t in titles))

    def test_categorize_helpers(self) -> None:
        # Import module functions without executing main.
        sys.path.insert(0, str(ROOT / "scripts"))
        import check_upstream_releases as mod  # noqa: WPS433

        sse = mod.categorize_text("feat", ["internal/proxy/sse.go"])
        self.assertEqual(sse["crates"][0], "router-sse")
        serving = mod.categorize_text("feat", ["internal/proxy/failover.go"])
        self.assertEqual(serving["crates"][0], "router-serving")
        ui = mod.categorize_text("chore", ["frontend/app/page.tsx"])
        self.assertEqual(ui["gate_flag"], "excluded")
        hmm = mod.categorize_text("hmm sidecar python", ["sidecars/hmm/server.py"])
        self.assertEqual(hmm["gate_flag"], "excluded")
        # Message-only path (no files) must not default frontend churn to router-core.
        msg = mod.categorize_text("fix: tweak dashboard layout for Next.js admin", [])
        self.assertEqual(msg["gate_flag"], "excluded")


class TestValidateFactorySeesUpstream(unittest.TestCase):
    def test_skill_frontmatter_exists(self) -> None:
        skill = ROOT / "skills" / "upstream-sync" / "SKILL.md"
        self.assertTrue(skill.is_file())
        text = skill.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("---\n"))
        self.assertIn("name: upstream-sync", text)
        self.assertIn("description:", text)


if __name__ == "__main__":
    unittest.main()
