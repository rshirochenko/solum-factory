#!/usr/bin/env python3
"""Structural eval suite for factory agent rules / skills / prompts (Issue #68).

Stdlib only. No LLM calls, no Node. Exit 0 on pass; non-zero on failure.
Writes a markdown + JSON report when --out-dir is set.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path

FACTORY = Path(__file__).resolve().parents[1]
REPO = FACTORY.parent
STAGES = FACTORY / "stages"
WORKERS = FACTORY / "workers"
SKILLS = FACTORY / "skills"
PSTACK = SKILLS / "pstack"
CATALOG = SKILLS / "pstack-index" / "catalog.yaml"
FACTORY_YAML = FACTORY / "factory.yaml"
AGENTS_MD = REPO / "AGENTS.md"


@dataclass
class Finding:
    eval_id: str
    severity: str  # "fail" | "warn"
    message: str
    path: str = ""


@dataclass
class Report:
    passed: bool
    findings: list[Finding] = field(default_factory=list)
    checks_run: list[str] = field(default_factory=list)

    def add(self, finding: Finding) -> None:
        self.findings.append(finding)
        if finding.severity == "fail":
            self.passed = False


FRONTMATTER_RE = re.compile(r"\A---\s*\n(.*?)\n---\s*\n", re.DOTALL)
NAME_RE = re.compile(r"^name:\s*(.+)$", re.MULTILINE)
DESC_RE = re.compile(r"^description:\s*(?:>\s*)?(.+)$", re.MULTILINE)


def _skill_dirs(root: Path) -> list[Path]:
    out: list[Path] = []
    if not root.is_dir():
        return out
    for path in sorted(root.rglob("SKILL.md")):
        out.append(path.parent)
    return out


def eval_skill_frontmatter(report: Report) -> None:
    report.checks_run.append("skill-frontmatter")
    for skill_dir in _skill_dirs(SKILLS):
        skill_md = skill_dir / "SKILL.md"
        text = skill_md.read_text(encoding="utf-8")
        rel = str(skill_md.relative_to(REPO))
        m = FRONTMATTER_RE.match(text)
        if not m:
            report.add(
                Finding(
                    "skill-frontmatter",
                    "fail",
                    "missing YAML frontmatter",
                    rel,
                )
            )
            continue
        fm = m.group(1)
        if not NAME_RE.search(fm):
            report.add(
                Finding("skill-frontmatter", "fail", "frontmatter missing name:", rel)
            )
        if not DESC_RE.search(fm):
            report.add(
                Finding(
                    "skill-frontmatter",
                    "fail",
                    "frontmatter missing description:",
                    rel,
                )
            )


def eval_stages_and_workers(report: Report) -> None:
    report.checks_run.append("stages-workers")
    required_stages = [
        "spec",
        "gate",
        "breakdown",
        "frame",
        "recall",
        "how",
        "architect",
        "implement",
        "review",
        "verify",
        "learn",
        "merge",
        "handoff",
    ]
    for stage in required_stages:
        path = STAGES / f"{stage}.md"
        if not path.is_file():
            report.add(
                Finding(
                    "stages-workers",
                    "fail",
                    f"missing stage prompt {stage}.md",
                    str(path.relative_to(REPO)),
                )
            )
    required_workers = [
        "foreman",
        "architect",
        "implementer",
        "reviewer",
        "verifier",
        "learner",
        "merger",
    ]
    for worker in required_workers:
        path = WORKERS / worker / "worker.md"
        if not path.is_file():
            report.add(
                Finding(
                    "stages-workers",
                    "fail",
                    f"missing worker {worker}/worker.md",
                    str(path.relative_to(REPO)),
                )
            )


def eval_agents_md_invariants(report: Report) -> None:
    report.checks_run.append("agents-md-invariants")
    if not AGENTS_MD.is_file():
        report.add(Finding("agents-md-invariants", "fail", "AGENTS.md missing", "AGENTS.md"))
        return
    text = AGENTS_MD.read_text(encoding="utf-8")
    needles = [
        ("zero Node", re.compile(r"zero\s+Node", re.I)),
        ("zero Python runtime", re.compile(r"zero\s+Python", re.I)),
        ("router-verify", re.compile(r"router-verify")),
        ("validate_factory.py", re.compile(r"validate_factory\.py")),
    ]
    for label, pat in needles:
        if not pat.search(text):
            report.add(
                Finding(
                    "agents-md-invariants",
                    "fail",
                    f"AGENTS.md missing required mention: {label}",
                    "AGENTS.md",
                )
            )


def eval_no_runtime_node_python_instructions(report: Report) -> None:
    """Product/runtime-facing skills must not tell agents to use Node or Python sidecars."""
    report.checks_run.append("no-runtime-node-python")
    # Skills that may mention Python for factory YAML only.
    allow_python = {
        SKILLS / "router-verify" / "SKILL.md",
        SKILLS / "ping-pong-verify" / "SKILL.md",
    }
    banned_node = re.compile(
        r"(?i)(\bnpm\b|\bpnpm\b|\byarn\b|\bnpx\b|package\.json|node_modules)"
    )
    banned_python_runtime = re.compile(
        r"(?i)(python\s+hmm|hmm\s+sidecar|task-domain\s+sidecar|uvicorn|fastapi\s+sidecar)"
    )
    for skill_md in sorted(SKILLS.glob("*/SKILL.md")):
        # Skip nested pstack plugin skills (upstream may mention TS tooling).
        if "pstack/" in str(skill_md.relative_to(SKILLS)):
            continue
        text = skill_md.read_text(encoding="utf-8")
        rel = str(skill_md.relative_to(REPO))
        if banned_node.search(text) and "Zero Node" not in text and "no Node" not in text:
            # Allow documents that ban Node while naming it.
            if not re.search(r"(?i)(zero\s+node|no\s+node|never.*npm|must not.*node)", text):
                report.add(
                    Finding(
                        "no-runtime-node-python",
                        "fail",
                        "skill appears to instruct Node/npm usage",
                        rel,
                    )
                )
        if skill_md not in allow_python and banned_python_runtime.search(text):
            report.add(
                Finding(
                    "no-runtime-node-python",
                    "fail",
                    "skill appears to instruct Python runtime sidecars",
                    rel,
                )
            )


def eval_catalog_stage_skills(report: Report) -> None:
    report.checks_run.append("catalog-stage-skills")
    if not CATALOG.is_file():
        report.add(
            Finding(
                "catalog-stage-skills",
                "fail",
                "missing pstack-index catalog",
                str(CATALOG.relative_to(REPO)),
            )
        )
        return
    text = CATALOG.read_text(encoding="utf-8")
    # Lightweight parse: lines under stageSkills entries look like "  - skill-name"
    # Resolve skill-name against skills/pstack/<name>/SKILL.md or principles/utilities paths.
    in_stage_skills = False
    skill_names: list[str] = []
    for line in text.splitlines():
        if line.startswith("stageSkills:"):
            in_stage_skills = True
            continue
        if in_stage_skills and line and not line[0].isspace() and not line.startswith("#"):
            # Next top-level key.
            if not line.startswith(" "):
                break
        if in_stage_skills:
            m = re.match(r"^\s+-\s+([A-Za-z0-9._-]+)\s*$", line)
            if m:
                skill_names.append(m.group(1))

    if not skill_names:
        report.add(
            Finding(
                "catalog-stage-skills",
                "fail",
                "catalog stageSkills produced zero skill names",
                str(CATALOG.relative_to(REPO)),
            )
        )
        return

    missing = []
    for name in sorted(set(skill_names)):
        candidates = [
            PSTACK / name / "SKILL.md",
            PSTACK / f"principle-{name}" / "SKILL.md",
        ]
        # Principles in catalog use full directory names already.
        if any(c.is_file() for c in candidates):
            continue
        # Also accept skills living directly under skills/pstack with the given name.
        found = list(PSTACK.glob(f"**/{name}/SKILL.md"))
        if not found:
            missing.append(name)
    # Allow a small set of known catalog aliases that map to principle-* dirs.
    # If still missing, fail — catalog drift is an eval failure.
    for name in missing:
        report.add(
            Finding(
                "catalog-stage-skills",
                "fail",
                f"catalog skill not found under skills/pstack: {name}",
                str(CATALOG.relative_to(REPO)),
            )
        )


def eval_hermetic_docs(report: Report) -> None:
    report.checks_run.append("hermetic-docs")
    docs = FACTORY / "docs" / "HERMETIC_BUILDS.md"
    budget = FACTORY / "docs" / "ci-time-budget.json"
    if not docs.is_file():
        report.add(
            Finding("hermetic-docs", "fail", "missing HERMETIC_BUILDS.md", str(docs))
        )
    if not budget.is_file():
        report.add(
            Finding(
                "hermetic-docs",
                "fail",
                "missing ci-time-budget.json",
                str(budget),
            )
        )
    else:
        data = json.loads(budget.read_text(encoding="utf-8"))
        if not isinstance(data.get("jobs"), dict) or not data["jobs"]:
            report.add(
                Finding(
                    "hermetic-docs",
                    "fail",
                    "ci-time-budget.json jobs must be a non-empty object",
                    str(budget.relative_to(REPO)),
                )
            )
    if FACTORY_YAML.is_file():
        ytxt = FACTORY_YAML.read_text(encoding="utf-8")
        if "hermeticBuilds:" not in ytxt:
            report.add(
                Finding(
                    "hermetic-docs",
                    "fail",
                    "factory.yaml missing x-pstack.hermeticBuilds",
                    str(FACTORY_YAML.relative_to(REPO)),
                )
            )


def eval_verify_skill_mentions_locked_nextest(report: Report) -> None:
    report.checks_run.append("router-verify-hermetic")
    path = SKILLS / "router-verify" / "SKILL.md"
    if not path.is_file():
        report.add(
            Finding(
                "router-verify-hermetic",
                "fail",
                "router-verify skill missing",
                str(path),
            )
        )
        return
    text = path.read_text(encoding="utf-8")
    for needle in ("--locked", "nextest", "HERMETIC_BUILDS"):
        if needle not in text:
            report.add(
                Finding(
                    "router-verify-hermetic",
                    "fail",
                    f"router-verify skill must mention {needle}",
                    str(path.relative_to(REPO)),
                )
            )


def run_evals() -> Report:
    report = Report(passed=True)
    eval_skill_frontmatter(report)
    eval_stages_and_workers(report)
    eval_agents_md_invariants(report)
    eval_no_runtime_node_python_instructions(report)
    eval_catalog_stage_skills(report)
    eval_hermetic_docs(report)
    eval_verify_skill_mentions_locked_nextest(report)
    return report


def render_markdown(report: Report) -> str:
    lines = [
        "# Agent evals report",
        "",
        f"**Result:** {'PASS' if report.passed else 'FAIL'}",
        "",
        "## Checks run",
        "",
    ]
    for c in report.checks_run:
        lines.append(f"- `{c}`")
    lines.extend(["", "## Findings", ""])
    if not report.findings:
        lines.append("_None._")
    else:
        for f in report.findings:
            loc = f" (`{f.path}`)" if f.path else ""
            lines.append(f"- **{f.severity}** `{f.eval_id}`{loc}: {f.message}")
    lines.append("")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=None,
        help="Write REPORT.md and report.json into this directory",
    )
    args = parser.parse_args(argv)
    report = run_evals()
    md = render_markdown(report)
    print(md)
    if args.out_dir:
        args.out_dir.mkdir(parents=True, exist_ok=True)
        (args.out_dir / "REPORT.md").write_text(md, encoding="utf-8")
        payload = {
            "passed": report.passed,
            "checks_run": report.checks_run,
            "findings": [asdict(f) for f in report.findings],
        }
        (args.out_dir / "report.json").write_text(
            json.dumps(payload, indent=2) + "\n", encoding="utf-8"
        )
    return 0 if report.passed else 1


if __name__ == "__main__":
    sys.exit(main())
