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

ROOT = Path(__file__).resolve().parents[1]
SCHEMAS = ROOT / "schemas"
FRONTMATTER_RE = re.compile(r"\A---\n(.*?)\n---\n?", re.DOTALL)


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
