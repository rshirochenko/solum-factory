#!/usr/bin/env python3
"""Validate solum-factory Open Factory Spec tree against bundled JSON Schemas."""

from __future__ import annotations

import re
import sys
from pathlib import Path

try:
    import yaml
except ImportError as exc:  # pragma: no cover
    raise SystemExit("PyYAML is required: pip install pyyaml") from exc

try:
    from jsonschema import Draft202012Validator
    from jsonschema.validators import validator_for
    from referencing import Registry, Resource
    from referencing.jsonschema import DRAFT202012
except ImportError as exc:  # pragma: no cover
    raise SystemExit(
        "jsonschema>=4.18 and referencing are required: "
        "pip install 'jsonschema>=4.18' referencing"
    ) from exc

FACTORY_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = FACTORY_ROOT.parent
# Factory-relative paths (factory.yaml, workers, skills, scripts, docs, …).
ROOT = FACTORY_ROOT
SCHEMAS = ROOT / "schemas"
BACKEND_CRATES = REPO_ROOT / "backend" / "crates"
FRONTMATTER_RE = re.compile(r"\A---\n(.*?)\n---\n?", re.DOTALL)
WRANGLER_CONFIGS = (
    REPO_ROOT / "backend" / "wrangler.jsonc",
    REPO_ROOT / "backend" / "deploy" / "cloudflare" / "wrangler.jsonc",
)


def _load_wrangler_secrets_gate():
    import importlib.util

    gate_path = Path(__file__).resolve().parent / "wrangler_secrets_gate.py"
    spec = importlib.util.spec_from_file_location("wrangler_secrets_gate", gate_path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {gate_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_wrangler_gate = _load_wrangler_secrets_gate()
wrangler_secret_looking_vars = _wrangler_gate.wrangler_secret_looking_vars
wrangler_preview_urls_disabled = _wrangler_gate.wrangler_preview_urls_disabled
wrangler_rate_limit_bindings_aligned = _wrangler_gate.wrangler_rate_limit_bindings_aligned
wrangler_observability_errors = _wrangler_gate.wrangler_observability_errors


def load_yaml(path: Path):
    with path.open(encoding="utf-8") as fh:
        return yaml.safe_load(fh)


def load_frontmatter(path: Path) -> dict:
    text = path.read_text(encoding="utf-8")
    match = FRONTMATTER_RE.match(text)
    if not match:
        raise ValueError(f"{path}: missing YAML frontmatter")
    data = yaml.safe_load(match.group(1)) or {}
    if not isinstance(data, dict):
        raise ValueError(f"{path}: frontmatter must be a mapping")
    return data


def build_registry() -> Registry:
    registry = Registry()
    for path in SCHEMAS.glob("*.schema.json"):
        contents = load_yaml(path) if path.suffix == ".yaml" else None
        if contents is None:
            import json

            contents = json.loads(path.read_text(encoding="utf-8"))
        resource = Resource.from_contents(contents, default_specification=DRAFT202012)
        # Allow $ref "common.schema.json#..." style used by open-factory-spec
        registry = registry.with_resource(path.name, resource)
        registry = registry.with_resource(f"./{path.name}", resource)
    return registry


def validator_for_schema(name: str, registry: Registry) -> Draft202012Validator:
    import json

    schema = json.loads((SCHEMAS / name).read_text(encoding="utf-8"))
    Validator = validator_for(schema)
    Validator.check_schema(schema)
    return Validator(schema, registry=registry)


def check_deploy_cloudflare_workflow() -> list[str]:
    """Assert deploy workflow uses production env + safe triggers + gate wait."""
    rel = ".github/workflows/deploy-cloudflare.yml"
    path = REPO_ROOT / rel
    if not path.is_file():
        return [f"{rel}: missing"]
    text = path.read_text(encoding="utf-8")
    errors: list[str] = []
    if re.search(r"(?m)^\s*pull_request(_target)?:", text):
        errors.append(f"{rel}: must not trigger on pull_request / pull_request_target")
    if re.search(r"(?m)^\s*workflow_run:", text):
        errors.append(f"{rel}: must not use workflow_run (fork-risk)")
    if "environment: production" not in text:
        errors.append(f"{rel}: deploy job must use environment: production")
    if "contents: read" not in text:
        errors.append(f"{rel}: must declare permissions contents: read")
    if "needs:" not in text:
        errors.append(f"{rel}: deploy job must needs: the gates job")
    if "deploy_cloudflare_gates.sh" not in text:
        errors.append(f"{rel}: must wait via factory/scripts/deploy_cloudflare_gates.sh")
    if "CLOUDFLARE_API_TOKEN" not in text:
        errors.append(f"{rel}: must reference CLOUDFLARE_API_TOKEN")
    docs = REPO_ROOT / "backend" / "docs" / "CLOUDFLARE_PRODUCTION.md"
    if not docs.is_file():
        errors.append("backend/docs/CLOUDFLARE_PRODUCTION.md: missing owner checklist")
    gates = ROOT / "scripts" / "deploy_cloudflare_gates.sh"
    if not gates.is_file():
        errors.append("scripts/deploy_cloudflare_gates.sh: missing")
    return errors


def collect_errors(validator, instance, label: str) -> list[str]:
    errors = sorted(validator.iter_errors(instance), key=lambda e: list(e.absolute_path))
    out = []
    for err in errors:
        path = "/".join(str(p) for p in err.absolute_path) or "(root)"
        out.append(f"{label}: {path}: {err.message}")
    return out


def stage_names(blueprint: dict) -> set[str]:
    names: set[str] = set()

    def walk(stages: dict):
        for name, stage in stages.items():
            names.add(name)
            if isinstance(stage, dict) and "stages" in stage:
                walk(stage["stages"])

    walk(blueprint.get("stages") or {})
    return names


def prompt_files(blueprint: dict) -> list[str]:
    files: list[str] = []

    def walk(stages: dict):
        for stage in stages.values():
            if not isinstance(stage, dict):
                continue
            prompt = stage.get("prompt")
            if isinstance(prompt, dict) and "file" in prompt:
                files.append(prompt["file"])
            if "stages" in stage:
                walk(stage["stages"])

    walk(blueprint.get("stages") or {})
    return files


def edge_targets(to_field) -> list[str]:
    if to_field is None:
        return []
    if isinstance(to_field, str):
        return [to_field]
    if isinstance(to_field, list):
        return [item.get("stage") for item in to_field if isinstance(item, dict) and item.get("stage")]
    return []


def collect_edge_refs(blueprint: dict) -> list[tuple[str, str]]:
    """Return (source_label, target) pairs for start/stage edges."""
    refs: list[tuple[str, str]] = []
    start = (blueprint.get("start") or {}).get("to")
    for target in edge_targets(start):
        refs.append(("start", target))

    def walk(stages: dict, prefix: str = ""):
        for name, stage in stages.items():
            label = f"{prefix}{name}"
            if not isinstance(stage, dict):
                continue
            for target in edge_targets(stage.get("to")):
                refs.append((label, target))
            nested_start = (stage.get("start") or {}).get("to")
            for target in edge_targets(nested_start):
                refs.append((f"{label}.start", target))
            if "stages" in stage:
                walk(stage["stages"], prefix=f"{label}/")

    walk(blueprint.get("stages") or {})
    return refs


def main() -> int:
    errors: list[str] = []
    registry = build_registry()

    factory_path = ROOT / "factory.yaml"
    factory = load_yaml(factory_path)
    errors.extend(
        collect_errors(validator_for_schema("factory.schema.json", registry), factory, "factory.yaml")
    )

    workers = {p.parent.name for p in (ROOT / "workers").glob("*/worker.md")}
    if "foreman" not in workers:
        errors.append("workers: missing foreman worker")
    foremen = []
    for path in sorted((ROOT / "workers").glob("*/worker.md")):
        fm = load_frontmatter(path)
        errors.extend(
            collect_errors(
                validator_for_schema("worker.schema.json", registry), fm, str(path.relative_to(ROOT))
            )
        )
        if fm.get("workerRole") == "foreman":
            foremen.append(path.parent.name)
    if len(foremen) != 1:
        errors.append(f"workers: expected exactly one foreman, found {foremen}")

    for path in sorted((ROOT / "runners").glob("*.yaml")):
        errors.extend(
            collect_errors(
                validator_for_schema("runner.schema.json", registry),
                load_yaml(path),
                str(path.relative_to(ROOT)),
            )
        )

    blueprint = factory.get("blueprint") or {}
    bp_stages = stage_names(blueprint)
    for rel in prompt_files(blueprint):
        if not (ROOT / rel).is_file():
            errors.append(f"blueprint: missing prompt file {rel}")

    root_worker = blueprint.get("worker")
    if root_worker and root_worker not in workers:
        errors.append(f"blueprint.worker: unknown worker {root_worker!r}")
    if root_worker and foremen and root_worker not in foremen:
        errors.append(
            f"blueprint.worker: must be the foreman worker, got {root_worker!r} (foreman={foremen[0]!r})"
        )

    for source, target in collect_edge_refs(blueprint):
        if target == "end":
            continue
        if target not in bp_stages:
            errors.append(f"blueprint edge {source} → {target!r}: unknown stage")

    # Implement-path rework symmetry: review/verify should be able to return to each path.
    x_pstack = factory.get("x-pstack") or {}
    implement_paths = set(x_pstack.get("implementPaths") or [])
    if implement_paths:
        review_targets = set(edge_targets((blueprint.get("stages") or {}).get("review", {}).get("to")))
        verify_targets = set(edge_targets((blueprint.get("stages") or {}).get("verify", {}).get("to")))
        for path in sorted(implement_paths):
            if path not in review_targets:
                errors.append(
                    f"blueprint review: missing rework edge to implement path {path!r}"
                )
            if path not in verify_targets:
                errors.append(
                    f"blueprint verify: missing rework edge to implement path {path!r}"
                )

    def check_stage_workers(stages: dict, prefix: str = ""):
        for name, stage in stages.items():
            worker = stage.get("worker")
            if worker and worker not in workers:
                errors.append(f"blueprint stage {prefix}{name}: unknown worker {worker!r}")
            if "stages" in stage:
                check_stage_workers(stage["stages"], prefix=f"{prefix}{name}/")

    check_stage_workers(blueprint.get("stages") or {})

    for path in sorted((ROOT / "automations").glob("*/automation.md")):
        fm = load_frontmatter(path)
        errors.extend(
            collect_errors(
                validator_for_schema("automation.schema.json", registry),
                fm,
                str(path.relative_to(ROOT)),
            )
        )
        stage = fm.get("stage")
        if stage and stage not in bp_stages:
            errors.append(f"{path.relative_to(ROOT)}: unknown stage {stage!r}")
        worker = fm.get("worker")
        if worker and worker not in workers:
            errors.append(f"{path.relative_to(ROOT)}: unknown worker {worker!r}")

    scorer_names: set[str] = set()
    for path in sorted((ROOT / "scorers").glob("*/scorer.md")):
        fm = load_frontmatter(path)
        body = FRONTMATTER_RE.sub("", path.read_text(encoding="utf-8"), count=1).strip()
        if not body:
            errors.append(f"{path.relative_to(ROOT)}: empty rubric body")
        errors.extend(
            collect_errors(
                validator_for_schema("scorer.schema.json", registry),
                fm,
                str(path.relative_to(ROOT)),
            )
        )
        name = fm.get("name")
        if name in scorer_names:
            errors.append(f"scorers: duplicate name {name!r}")
        scorer_names.add(name)
        for stage in fm.get("stages") or []:
            if stage not in bp_stages:
                errors.append(f"{path.relative_to(ROOT)}: unknown stage {stage!r}")
        for worker in fm.get("workers") or []:
            if worker not in workers:
                errors.append(f"{path.relative_to(ROOT)}: unknown worker {worker!r}")

    # Skills: require SKILL.md with name+description frontmatter
    for skill_md in sorted((ROOT / "skills").rglob("SKILL.md")):
        fm = load_frontmatter(skill_md)
        if not fm.get("name") or not fm.get("description"):
            errors.append(f"{skill_md.relative_to(ROOT)}: frontmatter needs name and description")

    catalog = ROOT / "skills/pstack-index/catalog.yaml"
    if catalog.is_file():
        cat = load_yaml(catalog)
        if not isinstance(cat, dict) or "principles" not in cat or "utilities" not in cat:
            errors.append("skills/pstack-index/catalog.yaml: missing principles/utilities")
        else:
            for entry in cat["principles"] + cat["utilities"]:
                path = ROOT / entry["path"] / "SKILL.md"
                if not path.is_file():
                    errors.append(f"catalog: missing {path.relative_to(ROOT)}")
            cat_flow = cat.get("blueprintFlow") or []
            cat_paths = cat.get("implementPaths") or []
            if cat_flow and cat_flow != (x_pstack.get("flow") or []):
                errors.append(
                    "catalog blueprintFlow diverges from factory.yaml x-pstack.flow"
                )
            if cat_paths and list(cat_paths) != list(x_pstack.get("implementPaths") or []):
                errors.append(
                    "catalog implementPaths diverges from factory.yaml x-pstack.implementPaths"
                )

    verify_skill = x_pstack.get("verifySkill")
    if verify_skill and not (ROOT / verify_skill / "SKILL.md").is_file():
        errors.append(f"x-pstack.verifySkill: missing {verify_skill}/SKILL.md")

    # Lean 4 formal verification gate (elan/lake; no Node / no Mathlib required).
    lean = x_pstack.get("leanVerification")
    if lean is not None:
        if not isinstance(lean, dict):
            errors.append("x-pstack.leanVerification: must be a mapping")
        else:
            skill = lean.get("skill")
            if not skill or not (ROOT / skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.leanVerification.skill: missing {skill}/SKILL.md"
                    if skill
                    else "x-pstack.leanVerification.skill: required"
                )
            checker = lean.get("checker")
            if not checker or not (ROOT / checker).is_file():
                errors.append(
                    f"x-pstack.leanVerification.checker: missing {checker}"
                    if checker
                    else "x-pstack.leanVerification.checker: required"
                )
            proofs_root = lean.get("proofsRoot")
            if not proofs_root or not (ROOT / proofs_root).is_dir():
                errors.append(
                    f"x-pstack.leanVerification.proofsRoot: missing {proofs_root}"
                    if proofs_root
                    else "x-pstack.leanVerification.proofsRoot: required"
                )
            docs = lean.get("docs")
            if docs and not (ROOT / docs).is_file():
                errors.append(f"x-pstack.leanVerification.docs: missing {docs}")
            toolchain = lean.get("toolchainFile")
            if toolchain and not (ROOT / toolchain).is_file():
                errors.append(
                    f"x-pstack.leanVerification.toolchainFile: missing {toolchain}"
                )

    # Kani bounded model checking gate (shell + Rust; no Node).
    kani = x_pstack.get("kaniVerification")
    if kani is not None:
        if not isinstance(kani, dict):
            errors.append("x-pstack.kaniVerification: must be a mapping")
        else:
            skill = kani.get("skill")
            if not skill or not (ROOT / skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.kaniVerification.skill: missing {skill}/SKILL.md"
                    if skill
                    else "x-pstack.kaniVerification.skill: required"
                )
            checker = kani.get("checker")
            if not checker or not (ROOT / checker).is_file():
                errors.append(
                    f"x-pstack.kaniVerification.checker: missing {checker}"
                    if checker
                    else "x-pstack.kaniVerification.checker: required"
                )
            docs = kani.get("docs")
            if docs and not (ROOT / docs).is_file():
                errors.append(f"x-pstack.kaniVerification.docs: missing {docs}")
            tool = kani.get("tool") or {}
            if not isinstance(tool, dict):
                errors.append("x-pstack.kaniVerification.tool: must be a mapping")
            else:
                if tool.get("name") and tool["name"] != "kani-verifier":
                    errors.append(
                        "x-pstack.kaniVerification.tool.name: must be kani-verifier"
                    )
                if not tool.get("version"):
                    errors.append("x-pstack.kaniVerification.tool.version: required")
            packages = kani.get("packages")
            if packages is not None:
                if not isinstance(packages, list) or not packages:
                    errors.append(
                        "x-pstack.kaniVerification.packages: non-empty list required"
                    )
                else:
                    for pkg in packages:
                        crate = BACKEND_CRATES / str(pkg)
                        if not crate.is_dir():
                            errors.append(
                                f"x-pstack.kaniVerification.packages: missing crate {pkg}"
                            )

    # TLA+/TLC formal verification gate (shell + Java; no Node).
    formal = x_pstack.get("formalVerification")
    if formal is not None:
        if not isinstance(formal, dict):
            errors.append("x-pstack.formalVerification: must be a mapping")
        else:
            skill = formal.get("skill")
            if not skill or not (ROOT / skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.formalVerification.skill: missing {skill}/SKILL.md"
                    if skill
                    else "x-pstack.formalVerification.skill: required"
                )
            checker = formal.get("checker")
            if not checker or not (ROOT / checker).is_file():
                errors.append(
                    f"x-pstack.formalVerification.checker: missing {checker}"
                    if checker
                    else "x-pstack.formalVerification.checker: required"
                )
            trace_checker = formal.get("traceChecker")
            if trace_checker and not (ROOT / trace_checker).is_file():
                errors.append(
                    f"x-pstack.formalVerification.traceChecker: missing {trace_checker}"
                )
            specs_root = formal.get("specsRoot")
            if not specs_root or not (ROOT / specs_root).is_dir():
                errors.append(
                    f"x-pstack.formalVerification.specsRoot: missing {specs_root}"
                    if specs_root
                    else "x-pstack.formalVerification.specsRoot: required"
                )
            docs = formal.get("docs")
            if docs and not (ROOT / docs).is_file():
                errors.append(f"x-pstack.formalVerification.docs: missing {docs}")
            tool = formal.get("tool") or {}
            if not isinstance(tool, dict):
                errors.append("x-pstack.formalVerification.tool: must be a mapping")
            else:
                if tool.get("name") and tool["name"] != "tla2tools":
                    errors.append(
                        "x-pstack.formalVerification.tool.name: must be tla2tools"
                    )
                if not tool.get("version"):
                    errors.append("x-pstack.formalVerification.tool.version: required")
                sha = tool.get("sha256")
                if not sha or len(str(sha)) != 64:
                    errors.append(
                        "x-pstack.formalVerification.tool.sha256: required 64-char hex"
                    )

    fuzz_skill = x_pstack.get("fuzzVerifySkill")
    if fuzz_skill and not (ROOT / fuzz_skill / "SKILL.md").is_file():
        errors.append(f"x-pstack.fuzzVerifySkill: missing {fuzz_skill}/SKILL.md")

    # Expanded tests: integration/e2e, insta, model-based, differential, OpenAPI.
    expanded = x_pstack.get("expandedTesting")
    if expanded is not None:
        if not isinstance(expanded, dict):
            errors.append("x-pstack.expandedTesting: must be a mapping")
        else:
            e_skill = expanded.get("skill")
            if not e_skill or not (ROOT / e_skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.expandedTesting.skill: missing {e_skill}/SKILL.md"
                    if e_skill
                    else "x-pstack.expandedTesting.skill: required"
                )
            for key in ("script", "liveWorkerScript", "docs", "fixtures"):
                rel = expanded.get(key)
                if not rel:
                    errors.append(f"x-pstack.expandedTesting.{key}: required")
                    continue
                if not (ROOT / rel).exists():
                    errors.append(f"x-pstack.expandedTesting.{key}: missing {rel}")
            openapi = expanded.get("openapi")
            if not openapi:
                errors.append("x-pstack.expandedTesting.openapi: required")
            else:
                # May be factory-relative (`docs/…`) or repo-relative via ../backend/…
                openapi_path = (ROOT / openapi).resolve()
                if not openapi_path.is_file():
                    errors.append(
                        f"x-pstack.expandedTesting.openapi: missing {openapi}"
                    )
            workflow = expanded.get("workflow")
            if not workflow:
                errors.append("x-pstack.expandedTesting.workflow: required")
            elif not (REPO_ROOT / workflow).is_file():
                errors.append(
                    f"x-pstack.expandedTesting.workflow: missing {workflow}"
                )
            else:
                wf_text = (REPO_ROOT / workflow).read_text(encoding="utf-8")
                for needle in (
                    "live_worker_smoke",
                    "solum-router.rshirochenko.workers.dev",
                    "schedule",
                ):
                    if needle not in wf_text:
                        errors.append(
                            f"x-pstack.expandedTesting.workflow: must mention {needle!r}"
                        )
                if any(
                    tok in wf_text
                    for tok in ("setup-node", "npm ", "pnpm ", "yarn ", "npx ")
                ):
                    errors.append(
                        "x-pstack.expandedTesting.workflow: must not use Node/npm/pnpm/yarn/npx"
                    )
            suites = expanded.get("suites")
            if not isinstance(suites, list) or not suites:
                errors.append(
                    "x-pstack.expandedTesting.suites: non-empty list required"
                )
            else:
                required = {
                    "integration",
                    "snapshots",
                    "model-based-failover",
                    "model-based-pin",
                    "model-based-sse",
                    "differential",
                    "openapi-contract",
                    "live-worker-smoke",
                }
                missing = sorted(required.difference(str(s) for s in suites))
                if missing:
                    errors.append(
                        f"x-pstack.expandedTesting.suites: missing {missing}"
                    )
            base_url = expanded.get("liveWorkerBaseUrl")
            if base_url != "https://solum-router.rshirochenko.workers.dev":
                errors.append(
                    "x-pstack.expandedTesting.liveWorkerBaseUrl: "
                    "must be https://solum-router.rshirochenko.workers.dev"
                )

    # Mutation testing gate (cargo-mutants): skill, script, config, thresholds.
    mutation = x_pstack.get("mutationVerify")
    if mutation is not None:
        if not isinstance(mutation, dict):
            errors.append("x-pstack.mutationVerify: must be a mapping")
        else:
            m_skill = mutation.get("skill")
            if not m_skill or not (ROOT / m_skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.mutationVerify.skill: missing {m_skill}/SKILL.md"
                    if m_skill
                    else "x-pstack.mutationVerify.skill: required"
                )
            for key in ("script", "config", "thresholds", "report", "workflow"):
                rel = mutation.get(key)
                if not rel:
                    errors.append(f"x-pstack.mutationVerify.{key}: required")
                    continue
                # Repo-root tooling paths (.cargo/, .github/) vs factory-relative.
                base = REPO_ROOT if str(rel).startswith((".cargo/", ".github/")) else ROOT
                if not (base / rel).is_file():
                    errors.append(f"x-pstack.mutationVerify.{key}: missing {rel}")
            tool_ver = mutation.get("toolVersion")
            if tool_ver is not None and not isinstance(tool_ver, str):
                errors.append("x-pstack.mutationVerify.toolVersion: must be a string")
            pkgs = mutation.get("criticalPackages")
            if pkgs is not None:
                if not isinstance(pkgs, list) or not pkgs:
                    errors.append(
                        "x-pstack.mutationVerify.criticalPackages: non-empty list required"
                    )
                else:
                    for pkg in pkgs:
                        if not (BACKEND_CRATES / str(pkg)).is_dir():
                            errors.append(
                                f"x-pstack.mutationVerify.criticalPackages: unknown crate {pkg!r}"
                            )

    # Runtime verification + safe rollout (invariants, sim, replay, gradual CF deploy).
    runtime_v = x_pstack.get("runtimeVerification")
    if runtime_v is None:
        errors.append("x-pstack.runtimeVerification: required")
    elif not isinstance(runtime_v, dict):
        errors.append("x-pstack.runtimeVerification: must be a mapping")
    else:
        rv_skill = runtime_v.get("skill")
        if not rv_skill or not (ROOT / rv_skill / "SKILL.md").is_file():
            errors.append(
                f"x-pstack.runtimeVerification.skill: missing {rv_skill}/SKILL.md"
                if rv_skill
                else "x-pstack.runtimeVerification.skill: required"
            )
        for key in ("script", "healthGate", "gradualDeploy", "docs", "fixtures"):
            rel = runtime_v.get(key)
            if not rel:
                errors.append(f"x-pstack.runtimeVerification.{key}: required")
                continue
            if not (ROOT / rel).exists():
                errors.append(f"x-pstack.runtimeVerification.{key}: missing {rel}")
        workflow = runtime_v.get("workflow")
        if not workflow:
            errors.append("x-pstack.runtimeVerification.workflow: required")
        elif not (REPO_ROOT / workflow).is_file():
            errors.append(
                f"x-pstack.runtimeVerification.workflow: missing {workflow}"
            )
        else:
            wf_text = (REPO_ROOT / workflow).read_text(encoding="utf-8")
            for needle in (
                "versions upload",
                "versions deploy",
                "cf_health_gate",
                "GRADUAL_PERCENT",
            ):
                if needle not in wf_text:
                    errors.append(
                        f"x-pstack.runtimeVerification.workflow: must mention {needle!r}"
                    )
            if any(
                tok in wf_text
                for tok in ("setup-node", "npm ", "pnpm ", "yarn ", "npx ")
            ):
                errors.append(
                    "x-pstack.runtimeVerification.workflow: must not use Node/npm/pnpm/yarn/npx"
                )
        telemetry = runtime_v.get("telemetry")
        if not isinstance(telemetry, dict):
            errors.append("x-pstack.runtimeVerification.telemetry: required mapping")
        else:
            allowed = {
                str(x) for x in (telemetry.get("allowed") or []) if x is not None
            }
            forbidden = {
                str(x) for x in (telemetry.get("forbidden") or []) if x is not None
            }
            for need in (
                "cloudflare-workers-observability",
                "cloudflare-analytics-engine",
                "posthog",
            ):
                if need not in allowed:
                    errors.append(
                        f"x-pstack.runtimeVerification.telemetry.allowed: must include {need!r}"
                    )
            for bad in ("opentelemetry", "prometheus"):
                if bad not in forbidden:
                    errors.append(
                        f"x-pstack.runtimeVerification.telemetry.forbidden: must include {bad!r}"
                    )
        gradual = runtime_v.get("gradual")
        if not isinstance(gradual, dict):
            errors.append("x-pstack.runtimeVerification.gradual: required mapping")
        else:
            if gradual.get("platform") != "cloudflare-workers-free":
                errors.append(
                    "x-pstack.runtimeVerification.gradual.platform: "
                    "must be cloudflare-workers-free"
                )
            if gradual.get("healthGate") is not True:
                errors.append(
                    "x-pstack.runtimeVerification.gradual.healthGate: must be true"
                )
            if gradual.get("autoRollback") is not True:
                errors.append(
                    "x-pstack.runtimeVerification.gradual.autoRollback: must be true"
                )
            pct = gradual.get("defaultPercent")
            if not isinstance(pct, int) or pct < 1 or pct > 100:
                errors.append(
                    "x-pstack.runtimeVerification.gradual.defaultPercent: int 1..100 required"
                )
        checks = runtime_v.get("checks")
        if not isinstance(checks, list) or not checks:
            errors.append(
                "x-pstack.runtimeVerification.checks: non-empty list required"
            )
        else:
            required = {
                "invariants",
                "simulation",
                "replay",
                "feature-flags",
                "gradual-deploy",
            }
            missing = sorted(required.difference(str(s) for s in checks))
            if missing:
                errors.append(
                    f"x-pstack.runtimeVerification.checks: missing {missing}"
                )
        # Invariants + simulation + replay sources must exist.
        inv = (
            REPO_ROOT
            / "backend/crates/router-serving/src/invariants.rs"
        )
        if not inv.is_file():
            errors.append(
                "x-pstack.runtimeVerification: missing "
                "backend/crates/router-serving/src/invariants.rs"
            )
        for test_name in ("simulation.rs", "replay.rs"):
            tpath = REPO_ROOT / "backend/crates/router-serving/tests" / test_name
            if not tpath.is_file():
                errors.append(
                    f"x-pstack.runtimeVerification: missing tests/{test_name}"
                )
        fixtures = runtime_v.get("fixtures")
        if fixtures:
            fix_dir = ROOT / fixtures
            ndjson = list(fix_dir.glob("*.ndjson")) if fix_dir.is_dir() else []
            if len(ndjson) < 1:
                errors.append(
                    f"x-pstack.runtimeVerification.fixtures: expected *.ndjson under {fixtures}"
                )
        gate_ids = {
            g.get("id")
            for g in (x_pstack.get("verificationGates") or [])
            if isinstance(g, dict)
        }
        if "runtime-verification" not in gate_ids:
            errors.append(
                "x-pstack.verificationGates: missing runtime-verification entry"
            )

    # Static analysis: Clippy/ast-grep/DAG/machete gates (no Node; no cargo-deny dupe).

    # Design-by-contract + SMT routing-config + statecharts (Z3 binary; no Node).
    dbc = x_pstack.get("designByContract")
    if dbc is None:
        errors.append("x-pstack.designByContract: required")
    elif not isinstance(dbc, dict):
        errors.append("x-pstack.designByContract: must be a mapping")
    else:
        skill = dbc.get("skill")
        if not skill or not (ROOT / skill / "SKILL.md").is_file():
            errors.append(
                f"x-pstack.designByContract.skill: missing {skill}/SKILL.md"
                if skill
                else "x-pstack.designByContract.skill: required"
            )
        checker = dbc.get("checker")
        if not checker or not (ROOT / checker).is_file():
            errors.append(
                f"x-pstack.designByContract.checker: missing {checker}"
                if checker
                else "x-pstack.designByContract.checker: required"
            )
        docs = dbc.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.designByContract.docs: missing {docs}"
                if docs
                else "x-pstack.designByContract.docs: required"
            )
        charts = dbc.get("statechartsRoot")
        if not charts or not (ROOT / charts).is_dir():
            errors.append(
                f"x-pstack.designByContract.statechartsRoot: missing {charts}"
                if charts
                else "x-pstack.designByContract.statechartsRoot: required"
            )
        else:
            for name in ("failover.mmd", "session_pin.mmd", "sse_lifecycle.mmd"):
                if not (ROOT / charts / name).is_file():
                    errors.append(
                        f"x-pstack.designByContract.statechartsRoot: missing {name}"
                    )
        for key in ("contractModule", "smtModule"):
            rel = dbc.get(key)
            if not rel or not (REPO_ROOT / rel).is_file():
                errors.append(
                    f"x-pstack.designByContract.{key}: missing {rel}"
                    if rel
                    else f"x-pstack.designByContract.{key}: required"
                )
        tool = dbc.get("tool") or {}
        if not isinstance(tool, dict):
            errors.append("x-pstack.designByContract.tool: must be a mapping")
        else:
            if tool.get("name") and tool["name"] != "z3":
                errors.append("x-pstack.designByContract.tool.name: must be z3")
            if not tool.get("version"):
                errors.append("x-pstack.designByContract.tool.version: required")
            sha = tool.get("sha256")
            if not sha or len(str(sha)) != 64:
                errors.append(
                    "x-pstack.designByContract.tool.sha256: required 64-char hex"
                )
        workflow = dbc.get("workflow")
        if not workflow:
            errors.append("x-pstack.designByContract.workflow: required")
        else:
            wf_path = (
                REPO_ROOT / workflow
                if str(workflow).startswith(".github/")
                else ROOT / workflow
            )
            if not wf_path.is_file():
                errors.append(
                    f"x-pstack.designByContract.workflow: missing {workflow}"
                )
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                if "smt_routing_check.sh" not in wf_text:
                    errors.append(
                        "x-pstack.designByContract.workflow: must invoke smt_routing_check.sh"
                    )
                if re.search(
                    r"setup-node|actions/setup-node|(^|\s)(npm|pnpm|yarn|npx)\s",
                    wf_text,
                    re.MULTILINE,
                ):
                    errors.append(
                        "x-pstack.designByContract.workflow: must not use Node/npm/pnpm/yarn/npx"
                    )
        machines = dbc.get("machines")
        expected_machines = {"failover", "session_pin", "sse_lifecycle"}
        if not isinstance(machines, list) or expected_machines - set(machines):
            errors.append(
                "x-pstack.designByContract.machines: must include failover, session_pin, sse_lifecycle"
            )
        packages = dbc.get("packages")
        if packages is not None:
            if not isinstance(packages, list) or not packages:
                errors.append(
                    "x-pstack.designByContract.packages: non-empty list required"
                )
            else:
                for pkg in packages:
                    if not (BACKEND_CRATES / str(pkg)).is_dir():
                        errors.append(
                            f"x-pstack.designByContract.packages: missing crate {pkg}"
                        )
        gates = x_pstack.get("verificationGates") or []
        gate_ids = {
            g.get("id")
            for g in gates
            if isinstance(g, dict) and isinstance(g.get("id"), str)
        }
        if "smt-routing-config" not in gate_ids:
            errors.append(
                "x-pstack.verificationGates: missing required gate id smt-routing-config"
            )

    # Static analysis: Clippy/ast-grep/DAG/machete gates (no Node; no cargo-deny dupe).
    static_analysis = x_pstack.get("staticAnalysis")
    if static_analysis is None:
        errors.append("x-pstack.staticAnalysis: required")
    elif not isinstance(static_analysis, dict):
        errors.append("x-pstack.staticAnalysis: must be a mapping")
    else:
        docs = static_analysis.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.staticAnalysis.docs: missing {docs}"
                if docs
                else "x-pstack.staticAnalysis.docs: required"
            )
        for key, base in (
            ("script", ROOT),
            ("dagScript", ROOT),
        ):
            rel = static_analysis.get(key)
            if not rel or not (base / rel).is_file():
                errors.append(
                    f"x-pstack.staticAnalysis.{key}: missing {rel}"
                    if rel
                    else f"x-pstack.staticAnalysis.{key}: required"
                )
        for key, root in (
            ("clippyToml", REPO_ROOT),
            ("sgconfig", REPO_ROOT),
        ):
            rel = static_analysis.get(key)
            if not rel or not (root / rel).is_file():
                errors.append(
                    f"x-pstack.staticAnalysis.{key}: missing {rel}"
                    if rel
                    else f"x-pstack.staticAnalysis.{key}: required"
                )
        rule_dir = static_analysis.get("ruleDir")
        if not rule_dir or not (ROOT / rule_dir).is_dir():
            errors.append(
                f"x-pstack.staticAnalysis.ruleDir: missing {rule_dir}"
                if rule_dir
                else "x-pstack.staticAnalysis.ruleDir: required"
            )
        else:
            rules = list((ROOT / rule_dir).glob("*.yml")) + list(
                (ROOT / rule_dir).glob("*.yaml")
            )
            if not rules:
                errors.append(
                    "x-pstack.staticAnalysis.ruleDir: expected at least one rule YAML"
                )
        workflow = static_analysis.get("workflow")
        if not workflow:
            errors.append("x-pstack.staticAnalysis.workflow: required")
        else:
            wf_path = (
                REPO_ROOT / workflow
                if str(workflow).startswith(".github/")
                else ROOT / workflow
            )
            if not wf_path.is_file():
                errors.append(f"x-pstack.staticAnalysis.workflow: missing {workflow}")
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                if "static_analysis.sh" not in wf_text:
                    errors.append(
                        "x-pstack.staticAnalysis.workflow: must invoke static_analysis.sh"
                    )
                if re.search(
                    r"setup-node|actions/setup-node|(^|\s)(npm|pnpm|yarn|npx)\s",
                    wf_text,
                    re.MULTILINE,
                ):
                    errors.append(
                        "x-pstack.staticAnalysis.workflow: must not use Node/npm/pnpm/yarn/npx"
                    )
                if "@ast-grep/cli" in wf_text or "npm i" in wf_text:
                    errors.append(
                        "x-pstack.staticAnalysis.workflow: must use Rust ast-grep binary, not npm"
                    )
        tools = static_analysis.get("tools")
        if not isinstance(tools, dict):
            errors.append("x-pstack.staticAnalysis.tools: must be a mapping")
        else:
            for tool in ("ast-grep", "cargo-machete"):
                entry = tools.get(tool)
                if not isinstance(entry, dict) or not entry.get("version"):
                    errors.append(
                        f"x-pstack.staticAnalysis.tools.{tool}.version: required"
                    )
        core = static_analysis.get("coreCrates")
        if not isinstance(core, list) or not core:
            errors.append("x-pstack.staticAnalysis.coreCrates: required non-empty list")
        else:
            for pkg in core:
                if not (BACKEND_CRATES / str(pkg)).is_dir():
                    errors.append(
                        f"x-pstack.staticAnalysis.coreCrates: unknown crate {pkg!r}"
                    )
        checks = static_analysis.get("checks")
        expected = {"clippy", "ast-grep", "dag", "machete"}
        if not isinstance(checks, list) or expected - set(checks):
            errors.append(
                "x-pstack.staticAnalysis.checks: must include clippy, ast-grep, dag, machete"
            )
        # verificationGates must reference the four static-analysis ids.
        gates = x_pstack.get("verificationGates") or []
        gate_ids = {
            g.get("id")
            for g in gates
            if isinstance(g, dict) and isinstance(g.get("id"), str)
        }
        for gid in (
            "static-analysis-clippy",
            "static-analysis-ast-grep",
            "static-analysis-dag",
            "static-analysis-machete",
        ):
            if gid not in gate_ids:
                errors.append(
                    f"x-pstack.verificationGates: missing required gate id {gid}"
                )

    # Codebase shape: codemod paths, audit doc, and check scripts.
    codebase_shape = x_pstack.get("codebaseShape")
    if codebase_shape is not None:
        if not isinstance(codebase_shape, dict):
            errors.append("x-pstack.codebaseShape: must be a mapping")
        else:
            docs = codebase_shape.get("docs")
            if not docs or not (ROOT / docs).is_file():
                errors.append(
                    f"x-pstack.codebaseShape.docs: missing {docs}"
                    if docs
                    else "x-pstack.codebaseShape.docs: required"
                )
            skill = codebase_shape.get("skill")
            if not skill or not (ROOT / skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.codebaseShape.skill: missing {skill}/SKILL.md"
                    if skill
                    else "x-pstack.codebaseShape.skill: required"
                )
            codemod = codebase_shape.get("codemod")
            if not isinstance(codemod, dict):
                errors.append("x-pstack.codebaseShape.codemod: must be a mapping")
            else:
                for key in ("astGrepConfig", "synTool", "astGrepVersion"):
                    if not codemod.get(key):
                        errors.append(f"x-pstack.codebaseShape.codemod.{key}: required")
                cfg = codemod.get("astGrepConfig")
                if cfg and not (ROOT / cfg).is_file():
                    errors.append(f"x-pstack.codebaseShape.codemod.astGrepConfig: missing {cfg}")
                syn_tool = codemod.get("synTool")
                if syn_tool and not (ROOT / syn_tool / "Cargo.toml").is_file():
                    errors.append(f"x-pstack.codebaseShape.codemod.synTool: missing {syn_tool}/Cargo.toml")
            for script in codebase_shape.get("checks") or []:
                if not script:
                    errors.append("x-pstack.codebaseShape.checks: empty entry")
                    continue
                if not (ROOT / script).is_file():
                    errors.append(f"x-pstack.codebaseShape.checks: missing {script}")

    # Hermetic builds / fast loops / agent evals (Issue #68).
    hermetic = x_pstack.get("hermeticBuilds")
    if hermetic is None:
        errors.append("x-pstack.hermeticBuilds: required")
    elif not isinstance(hermetic, dict):
        errors.append("x-pstack.hermeticBuilds: must be a mapping")
    else:
        docs = hermetic.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.hermeticBuilds.docs: missing {docs}"
                if docs
                else "x-pstack.hermeticBuilds.docs: required"
            )
        for key in (
            "timeBudget",
            "reproScript",
            "timeBudgetScript",
            "agentEvalsScript",
            "agentEvalsTests",
        ):
            rel = hermetic.get(key)
            if not rel or not (ROOT / rel).is_file():
                errors.append(
                    f"x-pstack.hermeticBuilds.{key}: missing {rel}"
                    if rel
                    else f"x-pstack.hermeticBuilds.{key}: required"
                )
        for key in ("rustToolchain", "nextestConfig"):
            rel = hermetic.get(key)
            if not rel:
                errors.append(f"x-pstack.hermeticBuilds.{key}: required")
                continue
            # factory-relative (`../rust-toolchain.toml`) or repo-relative.
            path = (ROOT / rel).resolve()
            if not path.is_file():
                alt = REPO_ROOT / str(rel).lstrip("./")
                path = alt if alt.is_file() else path
            if not path.is_file():
                errors.append(f"x-pstack.hermeticBuilds.{key}: missing {rel}")
        for key in ("workflow", "agentEvalsWorkflow"):
            rel = hermetic.get(key)
            if not rel:
                errors.append(f"x-pstack.hermeticBuilds.{key}: required")
                continue
            wf_path = (
                REPO_ROOT / rel
                if str(rel).startswith(".github/")
                else ROOT / rel
            )
            if not wf_path.is_file():
                errors.append(f"x-pstack.hermeticBuilds.{key}: missing {rel}")
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                if key == "workflow":
                    for needle in (
                        "cargo nextest",
                        "--locked",
                        "repro_build.sh",
                        "ci_time_budget.sh",
                        "sccache",
                    ):
                        if needle not in wf_text:
                            errors.append(
                                f"x-pstack.hermeticBuilds.workflow: must mention {needle!r}"
                            )
                if key == "agentEvalsWorkflow":
                    for needle in ("agent_evals.py", "schedule", "workflow_dispatch"):
                        if needle not in wf_text:
                            errors.append(
                                "x-pstack.hermeticBuilds.agentEvalsWorkflow: "
                                f"must mention {needle!r}"
                            )
                if re.search(
                    r"setup-node|actions/setup-node|(^|\s)(npm|pnpm|yarn|npx)\s",
                    wf_text,
                    re.MULTILINE,
                ):
                    errors.append(
                        f"x-pstack.hermeticBuilds.{key}: must not use Node/npm/pnpm/yarn/npx"
                    )
        channel = hermetic.get("rustToolchainChannel")
        if not channel or not isinstance(channel, str):
            errors.append("x-pstack.hermeticBuilds.rustToolchainChannel: required string")
        else:
            rt = REPO_ROOT / "rust-toolchain.toml"
            if rt.is_file() and channel not in rt.read_text(encoding="utf-8"):
                errors.append(
                    "x-pstack.hermeticBuilds.rustToolchainChannel: "
                    f"must match rust-toolchain.toml ({channel!r} not found)"
                )
        shards = hermetic.get("nextestShards")
        if shards != 2:
            errors.append("x-pstack.hermeticBuilds.nextestShards: must be 2")
        if hermetic.get("fuzzSmokeParallel") is not True:
            errors.append("x-pstack.hermeticBuilds.fuzzSmokeParallel: must be true")
        if hermetic.get("fuzzSmokeSecs") != 60:
            errors.append("x-pstack.hermeticBuilds.fuzzSmokeSecs: must be 60")
        tools = hermetic.get("tools")
        if not isinstance(tools, dict):
            errors.append("x-pstack.hermeticBuilds.tools: must be a mapping")
        else:
            for tool in ("cargo-nextest", "sccache"):
                entry = tools.get(tool)
                if not isinstance(entry, dict) or not entry.get("version"):
                    errors.append(
                        f"x-pstack.hermeticBuilds.tools.{tool}.version: required"
                    )
        expected_checks = {
            "locked-builds",
            "repro-build",
            "nextest-sharded",
            "sccache-rust-cache",
            "ci-time-budget",
            "agent-evals",
        }
        checks = hermetic.get("checks")
        if not isinstance(checks, list) or expected_checks - set(checks):
            errors.append(
                "x-pstack.hermeticBuilds.checks: must include "
                + ", ".join(sorted(expected_checks))
            )
        # verificationGates must reference hermetic ids.
        gates = x_pstack.get("verificationGates") or []
        gate_ids = {
            g.get("id")
            for g in gates
            if isinstance(g, dict) and isinstance(g.get("id"), str)
        }
        for gid in ("hermetic-repro-build", "ci-time-budget", "agent-evals"):
            if gid not in gate_ids:
                errors.append(
                    f"x-pstack.verificationGates: missing required gate id {gid}"
                )
        # Fuzz workflow must parallelize smoke without cutting per-target seconds.
        fuzz_wf = REPO_ROOT / ".github/workflows/fuzz.yml"
        if fuzz_wf.is_file():
            fuzz_text = fuzz_wf.read_text(encoding="utf-8")
            if "FUZZ_SMOKE_SECS_DEFAULT" not in fuzz_text:
                errors.append(
                    "x-pstack.hermeticBuilds: fuzz.yml must keep FUZZ_SMOKE_SECS_DEFAULT"
                )
            if "FUZZ_SMOKE_PARALLEL" not in fuzz_text:
                errors.append(
                    "x-pstack.hermeticBuilds: fuzz.yml must enable FUZZ_SMOKE_PARALLEL"
                )
            if "60" not in fuzz_text:
                errors.append(
                    "x-pstack.hermeticBuilds: fuzz smoke must retain 60s/target coverage"
                )
        # CI nextest job must exercise --partition sharding.
        ci_wf = REPO_ROOT / ".github/workflows/ci.yml"
        if ci_wf.is_file():
            ci_text = ci_wf.read_text(encoding="utf-8")
            if "--partition" not in ci_text or "hash:" not in ci_text:
                errors.append(
                    "x-pstack.hermeticBuilds: ci.yml must run nextest --partition hash:M/N"
                )

    # Security scanning: cargo-deny policy + GitHub workflow/dependabot must exist.
    security = x_pstack.get("securityScan")
    if security is not None:
        if not isinstance(security, dict):
            errors.append("x-pstack.securityScan: must be a mapping")
        else:
            docs = security.get("docs")
            if docs and not (ROOT / docs).is_file():
                errors.append(f"x-pstack.securityScan.docs: missing {docs}")

            policy = security.get("policy")
            if not policy:
                errors.append("x-pstack.securityScan.policy: required")
            elif policy != "deny.toml" and not str(policy).endswith("/deny.toml"):
                errors.append(
                    "x-pstack.securityScan.policy: expected deny.toml at repo root"
                )
            if not (REPO_ROOT / "deny.toml").is_file():
                errors.append("securityScan: repo-root deny.toml is required")

            for key in ("workflow", "dependabot"):
                rel = security.get(key)
                if not rel:
                    errors.append(f"x-pstack.securityScan.{key}: required")
                    continue
                if not (REPO_ROOT / rel).is_file():
                    errors.append(f"x-pstack.securityScan.{key}: missing {rel}")

            if not (REPO_ROOT / ".github" / "workflows" / "security.yml").is_file():
                errors.append("securityScan: .github/workflows/security.yml is required")

            tools = security.get("tools")
            if tools is not None and not isinstance(tools, dict):
                errors.append("x-pstack.securityScan.tools: must be a mapping")

            label = security.get("issueLabel")
            if label is not None and label != "security-finding":
                errors.append(
                    "x-pstack.securityScan.issueLabel: must be security-finding"
                )

    # Weekly dependency freshness: checker + workflow + single deps-refresh issue.
    deps_refresh = x_pstack.get("depsRefresh")
    if deps_refresh is not None:
        if not isinstance(deps_refresh, dict):
            errors.append("x-pstack.depsRefresh: must be a mapping")
        else:
            docs = deps_refresh.get("docs")
            if not docs or not (ROOT / docs).is_file():
                errors.append(
                    f"x-pstack.depsRefresh.docs: missing {docs}"
                    if docs
                    else "x-pstack.depsRefresh.docs: required"
                )
            for key in ("checker", "tests"):
                rel = deps_refresh.get(key)
                if not rel or not (ROOT / rel).is_file():
                    errors.append(
                        f"x-pstack.depsRefresh.{key}: missing {rel}"
                        if rel
                        else f"x-pstack.depsRefresh.{key}: required"
                    )
            workflow = deps_refresh.get("workflow")
            if not workflow:
                errors.append("x-pstack.depsRefresh.workflow: required")
            else:
                wf_path = REPO_ROOT / workflow
                if not wf_path.is_file():
                    errors.append(f"x-pstack.depsRefresh.workflow: missing {workflow}")
                else:
                    wf_text = wf_path.read_text(encoding="utf-8")
                    if "schedule:" not in wf_text or "workflow_dispatch:" not in wf_text:
                        errors.append(
                            "x-pstack.depsRefresh.workflow: must be schedule + workflow_dispatch"
                        )
                    if "deps-refresh" not in wf_text:
                        errors.append(
                            "x-pstack.depsRefresh.workflow: must reference deps-refresh"
                        )
                    # Must be able to file issues (unlike refactor-signals).
                    if "gh issue create" not in wf_text:
                        errors.append(
                            "x-pstack.depsRefresh.workflow: must open/update deps-refresh issues"
                        )
                    # Zero Node in this workflow.
                    if re.search(
                        r"setup-node|actions/setup-node|(^|\s)(npm|pnpm|yarn|npx)\s",
                        wf_text,
                        re.MULTILINE,
                    ):
                        errors.append(
                            "x-pstack.depsRefresh.workflow: must not use Node/npm/pnpm/yarn/npx"
                        )
            if deps_refresh.get("issueLabel") != "deps-refresh":
                errors.append("x-pstack.depsRefresh.issueLabel: must be 'deps-refresh'")
            if deps_refresh.get("maxOpenIssues") != 1:
                errors.append("x-pstack.depsRefresh.maxOpenIssues: must be 1")
            if deps_refresh.get("opensIssues") is not True:
                errors.append("x-pstack.depsRefresh.opensIssues: must be true")
            checks = deps_refresh.get("checks")
            required_checks = {
                "crates",
                "toolchain",
                "github-actions",
                "wrangler",
                "upstream-watermark",
            }
            if not isinstance(checks, list) or required_checks - set(checks):
                missing = sorted(required_checks - set(checks or []))
                errors.append(
                    f"x-pstack.depsRefresh.checks: missing {missing}"
                )
            intake = deps_refresh.get("intakeLabels") or []
            for need in ("deps-refresh", "factory:solum", "factory:router"):
                if need not in intake:
                    errors.append(
                        f"x-pstack.depsRefresh.intakeLabels: must include {need!r}"
                    )

            # Offline unit tests (stdlib; no network).
            test_rel = deps_refresh.get("tests")
            if test_rel and (ROOT / test_rel).is_file():
                import subprocess

                proc = subprocess.run(
                    [sys.executable, "-m", "unittest", test_rel],
                    cwd=str(ROOT),
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if proc.returncode != 0:
                    errors.append(
                        f"{test_rel} failed:\n"
                        + (proc.stderr or proc.stdout or "(no output)")
                    )


    # Daily planted-defect canary: checker + workflow + 8 seeds + escape/stale issues.
    canary = x_pstack.get("canary")
    if canary is None:
        errors.append("x-pstack.canary: required")
    elif not isinstance(canary, dict):
        errors.append("x-pstack.canary: must be a mapping")
    else:
        docs = canary.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.canary.docs: missing {docs}"
                if docs
                else "x-pstack.canary.docs: required"
            )
        for key in ("checker", "tests"):
            rel = canary.get(key)
            if not rel or not (ROOT / rel).is_file():
                errors.append(
                    f"x-pstack.canary.{key}: missing {rel}"
                    if rel
                    else f"x-pstack.canary.{key}: required"
                )
        workflow = canary.get("workflow")
        if not workflow:
            errors.append("x-pstack.canary.workflow: required")
        else:
            wf_path = REPO_ROOT / workflow
            if not wf_path.is_file():
                errors.append(f"x-pstack.canary.workflow: missing {workflow}")
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                if "schedule:" not in wf_text or "workflow_dispatch:" not in wf_text:
                    errors.append(
                        "x-pstack.canary.workflow: must be schedule + workflow_dispatch"
                    )
                for needle in (
                    "verification-escape",
                    "canary-stale",
                    "draft",
                ):
                    if needle not in wf_text:
                        errors.append(
                            f"x-pstack.canary.workflow: must mention {needle!r}"
                        )
                # Draft PR path (weekly e2e).
                if "gh pr create" not in wf_text and "pr create" not in wf_text:
                    errors.append(
                        "x-pstack.canary.workflow: must open a draft PR for e2e"
                    )
                if re.search(
                    r"setup-node|actions/setup-node|(^|\s)(npm|pnpm|yarn|npx)\s",
                    wf_text,
                    re.MULTILINE,
                ):
                    errors.append(
                        "x-pstack.canary.workflow: must not use Node/npm/pnpm/yarn/npx"
                    )
                # Offline unittest job.
                if "unittest" not in wf_text or "test_canary" not in wf_text:
                    errors.append(
                        "x-pstack.canary.workflow: must run offline test_canary unittest"
                    )

        if canary.get("seedCount") != 8:
            errors.append("x-pstack.canary.seedCount: must be 8")
        if canary.get("opensIssues") is not True:
            errors.append("x-pstack.canary.opensIssues: must be true")
        if canary.get("neverMergeCanaryPrs") is not True:
            errors.append("x-pstack.canary.neverMergeCanaryPrs: must be true")

        labels = canary.get("labels") or {}
        if not isinstance(labels, dict):
            errors.append("x-pstack.canary.labels: must be a mapping")
        else:
            if labels.get("canaryPr") != "canary":
                errors.append("x-pstack.canary.labels.canaryPr: must be 'canary'")
            if labels.get("escape") != "verification-escape":
                errors.append(
                    "x-pstack.canary.labels.escape: must be 'verification-escape'"
                )
            if labels.get("stale") != "canary-stale":
                errors.append("x-pstack.canary.labels.stale: must be 'canary-stale'")

        allowed = canary.get("allowedGates") or []
        required_gates = {
            "cargo-test-proptest",
            "fuzz-smoke",
            "kani",
            "tla_trace",
            "lean_diff",
            "mutants",
        }
        if not isinstance(allowed, list) or required_gates - set(allowed):
            missing = sorted(required_gates - set(allowed or []))
            errors.append(f"x-pstack.canary.allowedGates: missing {missing}")

        intake = canary.get("intakeLabels") or []
        for need in (
            "verification-escape",
            "canary-stale",
            "factory:solum",
            "factory:router",
            "factory-practice",
        ):
            if need not in intake:
                errors.append(f"x-pstack.canary.intakeLabels: must include {need!r}")

        canaries_root = canary.get("canariesRoot") or "canaries"
        seeds_dir = ROOT / canaries_root
        if not seeds_dir.is_dir():
            errors.append(f"x-pstack.canary.canariesRoot: missing {canaries_root}")
        else:
            seeds = sorted(
                d.name
                for d in seeds_dir.iterdir()
                if d.is_dir()
                and (d / "defect.patch").is_file()
                and (d / "expect.yaml").is_file()
            )
            if len(seeds) != 8:
                errors.append(
                    f"x-pstack.canary: expected 8 seeds under {canaries_root}, found {len(seeds)}"
                )
            else:
                # All 8 seeds must apply cleanly (git apply --check).
                import subprocess

                proc = subprocess.run(
                    [
                        sys.executable,
                        str(ROOT / "scripts" / "canary.py"),
                        "--check-apply",
                    ],
                    cwd=str(REPO_ROOT),
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if proc.returncode != 0:
                    errors.append(
                        "x-pstack.canary: --check-apply failed for seed patches:\n"
                        + (proc.stderr or proc.stdout or "(no output)")
                    )

        # merge.md and auto-merge must mention canary (never merge canary PRs).
        merge_md = ROOT / "stages" / "merge.md"
        if merge_md.is_file():
            merge_text = merge_md.read_text(encoding="utf-8").lower()
            if "canary" not in merge_text:
                errors.append("stages/merge.md: must mention canary (never merge)")
        else:
            errors.append("stages/merge.md: missing")
        auto_merge = ROOT / "automations" / "auto-merge" / "automation.md"
        if auto_merge.is_file():
            am_text = auto_merge.read_text(encoding="utf-8").lower()
            if "canary" not in am_text:
                errors.append(
                    "automations/auto-merge/automation.md: must mention canary"
                )
        else:
            errors.append("automations/auto-merge/automation.md: missing")

        # Offline unit tests (stdlib; no network).
        test_rel = canary.get("tests")
        if test_rel and (ROOT / test_rel).is_file():
            import subprocess

            proc = subprocess.run(
                [sys.executable, "-m", "unittest", test_rel],
                cwd=str(ROOT),
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode != 0:
                errors.append(
                    f"{test_rel} failed:\n"
                    + (proc.stderr or proc.stdout or "(no output)")
                )

    # planted-defect-canary must appear in verificationGates
    gates = x_pstack.get("verificationGates") or []
    gate_ids = {
        g.get("id") for g in gates if isinstance(g, dict)
    }
    if "planted-defect-canary" not in gate_ids:
        errors.append(
            "x-pstack.verificationGates: missing planted-defect-canary entry"
        )


    # Self-directed refactoring policy: foreman section + signals workflow/script/docs.
    refactor = x_pstack.get("refactoringPolicy")
    if refactor is None:
        errors.append("x-pstack.refactoringPolicy: required")
    elif not isinstance(refactor, dict):
        errors.append("x-pstack.refactoringPolicy: must be a mapping")
    else:
        docs = refactor.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.refactoringPolicy.docs: missing {docs}"
                if docs
                else "x-pstack.refactoringPolicy.docs: required"
            )
        script = refactor.get("script")
        if not script or not (ROOT / script).is_file():
            errors.append(
                f"x-pstack.refactoringPolicy.script: missing {script}"
                if script
                else "x-pstack.refactoringPolicy.script: required"
            )
        else:
            script_text = (ROOT / script).read_text(encoding="utf-8")
            if "gh issue create" in script_text or "issues.create" in script_text:
                errors.append(
                    "x-pstack.refactoringPolicy.script: must not open GitHub issues"
                )
        workflow = refactor.get("workflow")
        if not workflow:
            errors.append("x-pstack.refactoringPolicy.workflow: required")
        else:
            wf_path = REPO_ROOT / workflow
            if not wf_path.is_file():
                errors.append(f"x-pstack.refactoringPolicy.workflow: missing {workflow}")
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                # Actionable issue creation only (ignore deny-list mentions in guards).
                if re.search(r"(?m)^\s*(-\s*)?gh\s+issue\s+create\b", wf_text) or (
                    "github.rest.issues.create" in wf_text
                ):
                    errors.append(
                        "x-pstack.refactoringPolicy.workflow: must not open GitHub issues"
                    )
                if "schedule:" not in wf_text or "workflow_dispatch:" not in wf_text:
                    errors.append(
                        "x-pstack.refactoringPolicy.workflow: must be weekly schedule + workflow_dispatch"
                    )
                if "refactor-signals.json" not in wf_text:
                    errors.append(
                        "x-pstack.refactoringPolicy.workflow: must upload refactor-signals.json"
                    )
        if refactor.get("label") != "refactor":
            errors.append("x-pstack.refactoringPolicy.label: must be 'refactor'")
        max_open = refactor.get("maxOpenIssues")
        if max_open != 1:
            errors.append("x-pstack.refactoringPolicy.maxOpenIssues: must be 1")
        budget = refactor.get("diffBudgetLines")
        if not isinstance(budget, int) or budget <= 0 or budget > 2000:
            errors.append(
                "x-pstack.refactoringPolicy.diffBudgetLines: positive int ≤ 2000 required"
            )
        if refactor.get("opensIssues") is not False:
            errors.append("x-pstack.refactoringPolicy.opensIssues: must be false")
        if refactor.get("decisionOwner") != "foreman":
            errors.append("x-pstack.refactoringPolicy.decisionOwner: must be 'foreman'")
        foreman_rel = refactor.get("foremanWorker") or "workers/foreman/worker.md"
        foreman_path = ROOT / foreman_rel
        if not foreman_path.is_file():
            errors.append(f"x-pstack.refactoringPolicy.foremanWorker: missing {foreman_rel}")
        else:
            body = foreman_path.read_text(encoding="utf-8")
            # Require the dedicated policy heading (not only a passing mention).
            if not re.search(r"(?m)^##\s+Refactoring policy\s*$", body):
                errors.append(
                    f"{foreman_rel}: missing '## Refactoring policy' section"
                )
            for needle in (
                "refactor-signals.json",
                "at most one open",
                "P0",
                "diff budget",
                "open PR",
                "behavior-preserving",
            ):
                if needle.lower() not in body.lower():
                    errors.append(
                        f"{foreman_rel}: Refactoring policy must mention {needle!r}"
                    )
            # Empty-queue seed may ask the foreman for a refactor outside daily cadence.
            if "empty-queue" not in body.lower() and "queue seed" not in body.lower():
                errors.append(
                    f"{foreman_rel}: must document empty-queue seed refactor fallback"
                )

    # Empty-queue seed: resolver fallback path must be present and non-empty.
    queue_seed = x_pstack.get("queueSeed")
    if queue_seed is None:
        errors.append("x-pstack.queueSeed: required")
    elif not isinstance(queue_seed, dict):
        errors.append("x-pstack.queueSeed: must be a mapping")
    else:
        docs = queue_seed.get("docs")
        if not docs or not (ROOT / docs).is_file():
            errors.append(
                f"x-pstack.queueSeed.docs: missing {docs}"
                if docs
                else "x-pstack.queueSeed.docs: required"
            )
        else:
            docs_text = (ROOT / docs).read_text(encoding="utf-8").lower()
            for needle in (
                "upstream-sync",
                "foreman-refactor",
                "promote-log-error",
                "implementparallelism",
                "auth_reject",
                "provider_misconfigured",
                "no-auto",
            ):
                if needle not in docs_text:
                    errors.append(
                        f"x-pstack.queueSeed.docs: must mention {needle!r}"
                    )
        planner = queue_seed.get("planner")
        if not planner or not (ROOT / planner).is_file():
            errors.append(
                f"x-pstack.queueSeed.planner: missing {planner}"
                if planner
                else "x-pstack.queueSeed.planner: required"
            )
        else:
            planner_text = (ROOT / planner).read_text(encoding="utf-8")
            if "FALLBACK_PATH" not in planner_text:
                errors.append(
                    "x-pstack.queueSeed.planner: must define FALLBACK_PATH"
                )
            # Import planner offline and assert non-empty fallback path.
            import importlib.util

            planner_path = ROOT / planner
            spec = importlib.util.spec_from_file_location(
                "queue_seed_planner", planner_path
            )
            if spec is None or spec.loader is None:
                errors.append(
                    f"x-pstack.queueSeed.planner: cannot load {planner}"
                )
            else:
                module = importlib.util.module_from_spec(spec)
                try:
                    spec.loader.exec_module(module)
                except Exception as exc:  # noqa: BLE001 — surface load errors
                    errors.append(
                        f"x-pstack.queueSeed.planner: import failed ({exc})"
                    )
                    module = None
                if module is not None:
                    path = getattr(module, "FALLBACK_PATH", None)
                    if not isinstance(path, list) or not path:
                        errors.append(
                            "x-pstack.queueSeed.planner: FALLBACK_PATH must be "
                            "a non-empty list (resolver fallback required)"
                        )
                    else:
                        expected = [
                            "upstream-sync",
                            "foreman-refactor",
                            "promote-log-error",
                        ]
                        if path != expected:
                            errors.append(
                                "x-pstack.queueSeed.planner: FALLBACK_PATH must be "
                                f"{expected}, got {path}"
                            )
                        cfg_path = queue_seed.get("fallbackPath")
                        if not isinstance(cfg_path, list) or not cfg_path:
                            errors.append(
                                "x-pstack.queueSeed.fallbackPath: required "
                                "non-empty list"
                            )
                        elif cfg_path != path:
                            errors.append(
                                "x-pstack.queueSeed.fallbackPath must equal "
                                "planner FALLBACK_PATH"
                            )
        tests_rel = queue_seed.get("tests")
        if not tests_rel or not (ROOT / tests_rel).is_file():
            errors.append(
                f"x-pstack.queueSeed.tests: missing {tests_rel}"
                if tests_rel
                else "x-pstack.queueSeed.tests: required"
            )
        else:
            import subprocess

            proc = subprocess.run(
                [sys.executable, "-m", "unittest", tests_rel],
                cwd=str(ROOT),
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode != 0:
                errors.append(
                    f"{tests_rel} failed:\n"
                    + (proc.stderr or proc.stdout or "(no output)")
                )
        if queue_seed.get("maxSeedFrom") != "implementParallelism":
            errors.append(
                "x-pstack.queueSeed.maxSeedFrom: must be 'implementParallelism'"
            )
        factory_par = x_pstack.get("implementParallelism")
        if factory_par != 5:
            errors.append(
                "x-pstack.implementParallelism: must be 5 (queue seed cap)"
            )
        if queue_seed.get("promoteSeverity") != "error":
            errors.append(
                "x-pstack.queueSeed.promoteSeverity: must be 'error' "
                "(never promote warnings)"
            )
        if queue_seed.get("promoteLabel") != "log-error":
            errors.append(
                "x-pstack.queueSeed.promoteLabel: must be 'log-error'"
            )
        if queue_seed.get("dropNoAutoOnPromote") is not True:
            errors.append(
                "x-pstack.queueSeed.dropNoAutoOnPromote: must be true"
            )
        never = queue_seed.get("neverRePromote") or []
        required_noise = {
            "auth_reject_401",
            "access_reject_403_root_ui",
            "probe_404_routes",
            "chat_route_get_options_404",
            "provider_misconfigured_503",
        }
        if not isinstance(never, list) or required_noise - set(never):
            errors.append(
                "x-pstack.queueSeed.neverRePromote: must include "
                + ", ".join(sorted(required_noise))
            )
        foreman_seed = queue_seed.get("foremanRefactor") or {}
        if not isinstance(foreman_seed, dict):
            errors.append("x-pstack.queueSeed.foremanRefactor: must be a mapping")
        else:
            if foreman_seed.get("allowOutsideDailyCadence") is not True:
                errors.append(
                    "x-pstack.queueSeed.foremanRefactor.allowOutsideDailyCadence: "
                    "must be true"
                )
            if foreman_seed.get("maxOpenIssues") != 1:
                errors.append(
                    "x-pstack.queueSeed.foremanRefactor.maxOpenIssues: must be 1"
                )

    # Per-PR sticky proof report: workflow + PR template section + script + docs.
    proof_report = x_pstack.get("proofReport")
    if proof_report is None:
        errors.append("x-pstack.proofReport: required")
    elif not isinstance(proof_report, dict):
        errors.append("x-pstack.proofReport: must be a mapping")
    else:
        script = proof_report.get("script")
        if not script or not (ROOT / script).is_file():
            errors.append(
                f"x-pstack.proofReport.script: missing {script}"
                if script
                else "x-pstack.proofReport.script: required"
            )
        workflow = proof_report.get("workflow")
        if not workflow:
            errors.append("x-pstack.proofReport.workflow: required")
        else:
            wf_path = (
                REPO_ROOT / workflow
                if str(workflow).startswith(".github/")
                else ROOT / workflow
            )
            if not wf_path.is_file():
                errors.append(f"x-pstack.proofReport.workflow: missing {workflow}")
            else:
                wf_text = wf_path.read_text(encoding="utf-8")
                if re.search(r"(?m)^\s*uses:\s*actions/github-script@", wf_text) or re.search(
                    r"(?m)^\s*uses:\s*actions/setup-node@", wf_text
                ):
                    errors.append(
                        "x-pstack.proofReport.workflow: must not use Node/github-script actions"
                    )
                if "proof_report.sh" not in wf_text:
                    errors.append(
                        "x-pstack.proofReport.workflow: must invoke proof_report.sh"
                    )
        docs = proof_report.get("docs")
        if docs and not (ROOT / docs).is_file():
            errors.append(f"x-pstack.proofReport.docs: missing {docs}")
        marker = proof_report.get("stickyMarker")
        if not marker or "solum-proof-report" not in str(marker):
            errors.append(
                "x-pstack.proofReport.stickyMarker: required (solum-proof-report)"
            )
        pr_template = proof_report.get("prTemplate") or ".github/PULL_REQUEST_TEMPLATE.md"
        pr_path = (
            REPO_ROOT / pr_template
            if str(pr_template).startswith(".github/")
            else ROOT / pr_template
        )
        if not pr_path.is_file():
            errors.append(f"x-pstack.proofReport.prTemplate: missing {pr_template}")
        else:
            pr_text = pr_path.read_text(encoding="utf-8")
            if "Proof evidence" not in pr_text:
                errors.append(
                    "x-pstack.proofReport.prTemplate: missing 'Proof evidence' section"
                )
        gates = proof_report.get("gates")
        expected_gates = {"tla", "lean", "kani", "fuzz", "mutants"}
        if not isinstance(gates, list) or expected_gates - set(gates):
            errors.append(
                "x-pstack.proofReport.gates: must include tla, lean, kani, fuzz, mutants"
            )

    # Upstream sync (weave-os/router → Solum): state file, skill, checker, Gate models.
    upstream = x_pstack.get("upstreamSync")
    if upstream is not None:
        if not isinstance(upstream, dict):
            errors.append("x-pstack.upstreamSync: must be a mapping")
        else:
            skill = upstream.get("skill")
            if not skill or not (ROOT / skill / "SKILL.md").is_file():
                errors.append(
                    f"x-pstack.upstreamSync.skill: missing {skill}/SKILL.md"
                    if skill
                    else "x-pstack.upstreamSync.skill: required"
                )
            state_file = upstream.get("stateFile")
            if not state_file:
                errors.append("x-pstack.upstreamSync.stateFile: required")
            else:
                state_path = ROOT / state_file
                if not state_path.is_file():
                    errors.append(f"x-pstack.upstreamSync.stateFile: missing {state_file}")
                else:
                    import json

                    try:
                        state = json.loads(state_path.read_text(encoding="utf-8"))
                    except json.JSONDecodeError as exc:
                        errors.append(f"{state_file}: invalid JSON ({exc})")
                        state = None
                    if isinstance(state, dict):
                        for key in (
                            "schema_version",
                            "upstream_repo",
                            "default_branch",
                            "last_synced_sha",
                            "mirror_rules",
                        ):
                            if key not in state:
                                errors.append(f"{state_file}: missing {key!r}")
                        rules = state.get("mirror_rules") or {}
                        if not isinstance(rules, dict) or "include" not in rules or "exclude" not in rules:
                            errors.append(f"{state_file}: mirror_rules needs include/exclude")
                        crate_map = rules.get("crate_map") if isinstance(rules, dict) else None
                        expected_crates = {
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
                        }
                        if not isinstance(crate_map, dict) or expected_crates - set(crate_map):
                            missing = sorted(expected_crates - set(crate_map or {}))
                            errors.append(
                                f"{state_file}: mirror_rules.crate_map missing {missing}"
                            )
                        if state.get("upstream_repo") != upstream.get("upstreamRepo"):
                            errors.append(
                                "upstreamSync.upstreamRepo diverges from state upstream_repo"
                            )
            checker = upstream.get("checker")
            if not checker or not (ROOT / checker).is_file():
                errors.append(
                    f"x-pstack.upstreamSync.checker: missing {checker}"
                    if checker
                    else "x-pstack.upstreamSync.checker: required"
                )
            impl_par = upstream.get("implementParallelism")
            factory_par = x_pstack.get("implementParallelism")
            if impl_par is not None and factory_par is not None and impl_par != factory_par:
                errors.append(
                    "x-pstack.upstreamSync.implementParallelism must equal "
                    f"x-pstack.implementParallelism ({factory_par})"
                )
            if impl_par is not None and impl_par > 5:
                errors.append("x-pstack.upstreamSync.implementParallelism: max 5 (Gate)")
            if upstream.get("planningModel") and upstream["planningModel"] != "gpt-6.3-astra":
                errors.append(
                    "x-pstack.upstreamSync.planningModel: must be gpt-6.3-astra (Gate)"
                )
            if upstream.get("implementModel") and upstream["implementModel"] != "gpt-6.2-sol":
                errors.append(
                    "x-pstack.upstreamSync.implementModel: must be gpt-6.2-sol (Gate)"
                )

    # Offline upstream-sync unit tests (stdlib; no network).
    test_script = ROOT / "scripts" / "test_upstream_sync.py"
    if test_script.is_file():
        import subprocess

        proc = subprocess.run(
            [sys.executable, "-m", "unittest", "scripts/test_upstream_sync.py"],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            errors.append(
                "scripts/test_upstream_sync.py failed:\n"
                + (proc.stderr or proc.stdout or "(no output)")
            )

    # Cloudflare deploy hardening: no secret-looking wrangler vars + safe workflow.
    for wrangler_path in WRANGLER_CONFIGS:
        errors.extend(
            wrangler_secret_looking_vars(wrangler_path, repo_root=REPO_ROOT)
        )
        errors.extend(
            wrangler_preview_urls_disabled(wrangler_path, repo_root=REPO_ROOT)
        )
        errors.extend(
            wrangler_rate_limit_bindings_aligned(wrangler_path, repo_root=REPO_ROOT)
        )
        errors.extend(
            wrangler_observability_errors(wrangler_path, repo_root=REPO_ROOT)
        )
    errors.extend(check_deploy_cloudflare_workflow())

    test_wrangler = ROOT / "scripts" / "test_wrangler_secrets.py"
    if test_wrangler.is_file():
        import subprocess

        proc = subprocess.run(
            [sys.executable, "-m", "unittest", "scripts/test_wrangler_secrets.py"],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            errors.append(
                "scripts/test_wrangler_secrets.py failed:\n"
                + (proc.stderr or proc.stdout or "(no output)")
            )

    # foreman-cf maintenance scheduler integration (pin, v0.2.0 factory, parity, wrangler, deploy).
    foreman_gate_path = ROOT / "scripts" / "foreman_cf_gate.py"
    if foreman_gate_path.is_file():
        import importlib.util

        fg_spec = importlib.util.spec_from_file_location(
            "foreman_cf_gate", foreman_gate_path
        )
        if fg_spec is not None and fg_spec.loader is not None:
            fg_mod = importlib.util.module_from_spec(fg_spec)
            fg_spec.loader.exec_module(fg_mod)
            errors.extend(
                fg_mod.validate_foreman_cf(
                    factory, factory_root=ROOT, repo_root=REPO_ROOT
                )
            )
    else:
        errors.append("scripts/foreman_cf_gate.py: missing")

    test_foreman = ROOT / "scripts" / "test_foreman_cf.py"
    if test_foreman.is_file():
        import subprocess

        proc = subprocess.run(
            [sys.executable, "-m", "unittest", "scripts/test_foreman_cf.py"],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            errors.append(
                "scripts/test_foreman_cf.py failed:\n"
                + (proc.stderr or proc.stdout or "(no output)")
            )

    if errors:
        print(f"FAIL ({len(errors)} issue(s))")
        for line in errors:
            print(f"  - {line}")
        return 1

    print(
        "OK: factory.yaml, "
        f"{len(workers)} workers, {len(bp_stages)} stages, "
        f"{len(list((ROOT / 'automations').glob('*/automation.md')))} automations, "
        f"{len(scorer_names)} scorers, skills frontmatter + catalog"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
