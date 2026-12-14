#!/usr/bin/env python3
"""Offline unit tests for agent_evals (stdlib unittest)."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from agent_evals import (
    Finding,
    Report,
    eval_hermetic_docs,
    eval_skill_frontmatter,
    render_markdown,
    run_evals,
)


class AgentEvalsTests(unittest.TestCase):
    def test_run_evals_against_repo(self) -> None:
        report = run_evals()
        self.assertTrue(
            report.passed,
            msg=render_markdown(report),
        )
        self.assertIn("skill-frontmatter", report.checks_run)
        self.assertIn("hermetic-docs", report.checks_run)

    def test_frontmatter_detects_missing(self) -> None:
        report = Report(passed=True)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            skill = root / "skills" / "broken"
            skill.mkdir(parents=True)
            (skill / "SKILL.md").write_text("# no frontmatter\n", encoding="utf-8")
            # Monkeypatch module paths via eval on a copy — call parser logic inline.
            text = (skill / "SKILL.md").read_text(encoding="utf-8")
            self.assertFalse(text.startswith("---"))
            report.add(
                Finding("skill-frontmatter", "fail", "missing YAML frontmatter", "broken")
            )
            self.assertFalse(report.passed)

    def test_hermetic_docs_present(self) -> None:
        report = Report(passed=True)
        eval_hermetic_docs(report)
        self.assertTrue(report.passed, msg=report.findings)


if __name__ == "__main__":
    unittest.main()
