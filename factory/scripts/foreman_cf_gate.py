#!/usr/bin/env python3
"""Validate foreman-cf integration: pin, v0.2.0 factory, workflow parity, wrangler, deploy."""

from __future__ import annotations

import importlib.util
import json
import re
from pathlib import Path

import yaml

SHA40_RE = re.compile(r"^[0-9a-f]{40}$")
SHA64_RE = re.compile(r"^[0-9a-f]{64}$")
FRONTMATTER_RE = re.compile(r"\A---\n(.*?)\n---\n?", re.DOTALL)
ALLOWLIST_ENTRY_RE = re.compile(
    r"'([a-z0-9-]+/[a-z0-9-]+)'\s*:\s*Object\.freeze\(\{\s*workflow:\s*'([a-z0-9._-]+\.yml)'",
    re.DOTALL,
)
CRON_FIELD_RE = re.compile(r"^[0-9*/,-]+$")
SUPPORTED_FACTORY_ENTRIES = frozenset(
    {"factory.yaml", "factory.yml", "workers", "automations", "stages", "README.md"}
)
ALLOWED_FACTORY_KEYS = frozenset(
    {"schemaVersion", "name", "description", "repositories", "workerDefaults", "blueprint"}
)
ALLOWED_WORKER_KEYS = frozenset({"description", "workerRole", "model"})
ALLOWED_AUTOMATION_KEYS = frozenset(
    {"displayName", "enabled", "worker", "stage", "model", "triggers"}
)
ALLOWED_TRIGGER_KEYS = frozenset({"provider", "event", "schedule"})
ALLOWED_SCHEDULE_KEYS = frozenset({"name", "cron"})


def _load_wrangler_gate():
    gate_path = Path(__file__).resolve().parent / "wrangler_secrets_gate.py"
    spec = importlib.util.spec_from_file_location("wrangler_secrets_gate", gate_path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {gate_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_wrangler = _load_wrangler_gate()


def _parse_frontmatter(path: Path) -> tuple[dict | None, list[str]]:
    text = path.read_text(encoding="utf-8")
    m = FRONTMATTER_RE.match(text)
    if not m:
        return None, [f"{path}: missing YAML frontmatter"]
    data = yaml.safe_load(m.group(1))
    if not isinstance(data, dict):
        return None, [f"{path}: frontmatter must be a mapping"]
    return data, []


def validate_pin(pin_path: Path, *, repo_root: Path | None = None) -> list[str]:
    label = _wrangler.display_path(pin_path, repo_root)
    if not pin_path.is_file():
        return [f"{label}: missing"]
    try:
        data = json.loads(pin_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return [f"{label}: invalid JSON: {exc}"]
    if not isinstance(data, dict):
        return [f"{label}: root must be an object"]
    errors: list[str] = []
    if data.get("repository") != "rshirochenko/foreman-cf":
        errors.append(f"{label}: repository must be 'rshirochenko/foreman-cf'")
    if data.get("url") != "https://github.com/rshirochenko/foreman-cf.git":
        errors.append(f"{label}: url must point to https://github.com/rshirochenko/foreman-cf.git")
    ref = data.get("ref")
    if not isinstance(ref, str) or not SHA40_RE.match(ref):
        errors.append(f"{label}: ref must be a pinned 40-char lowercase commit SHA")
    if data.get("spec_version") != "0.2.0":
        errors.append(f"{label}: spec_version must be '0.2.0'")
    wb_ver = data.get("wasm_bindgen_version")
    if not isinstance(wb_ver, str) or not wb_ver:
        errors.append(f"{label}: wasm_bindgen_version required")
    wb_sha = data.get("wasm_bindgen_linux_x86_64_sha256")
    if not isinstance(wb_sha, str) or not SHA64_RE.match(wb_sha):
        errors.append(f"{label}: wasm_bindgen_linux_x86_64_sha256 must be a 64-char hex SHA-256")
    if data.get("max_schedules") != 10:
        errors.append(f"{label}: max_schedules must be 10 (foreman-cf MAX_SCHEDULES)")
    return errors


def parse_v02_schedules(
    factory_dir: Path, *, repo_root: Path | None = None, max_schedules: int = 10
) -> tuple[dict[tuple[str, str], str], list[str]]:
    """Validate foreman-cf Open Factory Spec v0.2.0 subtree and return {(automation, schedule): cron}."""
    label = _wrangler.display_path(factory_dir, repo_root)
    schedules: dict[tuple[str, str], str] = {}
    if not factory_dir.is_dir() or factory_dir.is_symlink():
        return schedules, [f"{label}: must be a real directory"]

    errors: list[str] = []
    entries = [p for p in sorted(factory_dir.iterdir()) if not p.name.startswith(".")]
    for entry in entries:
        if entry.is_symlink():
            errors.append(f"{label}/{entry.name}: symlinks are rejected by foreman-cf")
        if entry.name not in SUPPORTED_FACTORY_ENTRIES:
            errors.append(f"{label}/{entry.name}: unsupported foreman-cf factory resource")

    fy = factory_dir / "factory.yaml"
    if not fy.is_file() or fy.is_symlink():
        errors.append(f"{label}/factory.yaml: missing regular file")
    else:
        f_data = yaml.safe_load(fy.read_text(encoding="utf-8"))
        if not isinstance(f_data, dict):
            errors.append(f"{label}/factory.yaml: must be a mapping")
        else:
            extra = set(f_data) - ALLOWED_FACTORY_KEYS
            if extra:
                errors.append(f"{label}/factory.yaml: unsupported keys {sorted(extra)}")
            if f_data.get("schemaVersion") != "0.2.0":
                errors.append(f"{label}/factory.yaml: schemaVersion must be '0.2.0'")
            if f_data.get("repositories") != []:
                errors.append(f"{label}/factory.yaml: repositories must be [] for foreman-cf")
            wd = f_data.get("workerDefaults")
            if not isinstance(wd, dict) or set(wd) != {"model"} or not isinstance(wd.get("model"), str):
                errors.append(f"{label}/factory.yaml: workerDefaults must only declare string model")

    workers_dir = factory_dir / "workers"
    worker_names: set[str] = set()
    foremen: list[str] = []
    if not workers_dir.is_dir() or workers_dir.is_symlink():
        errors.append(f"{label}/workers: missing directory")
    else:
        for wdir in sorted(p for p in workers_dir.iterdir() if not p.name.startswith(".")):
            if not wdir.is_dir() or wdir.is_symlink():
                errors.append(f"{label}/workers/{wdir.name}: must be a real directory")
                continue
            files = [p.name for p in sorted(wdir.iterdir()) if not p.name.startswith(".")]
            if files != ["worker.md"]:
                errors.append(f"{label}/workers/{wdir.name}: must contain only worker.md")
                continue
            wmd = wdir / "worker.md"
            if wmd.is_symlink():
                errors.append(f"{label}/workers/{wdir.name}/worker.md: symlink not allowed")
                continue
            fm, fm_errs = _parse_frontmatter(wmd)
            errors.extend(fm_errs)
            if fm is not None:
                extra = set(fm) - ALLOWED_WORKER_KEYS
                if extra:
                    errors.append(f"{label}/workers/{wdir.name}: unsupported keys {sorted(extra)}")
                worker_names.add(wdir.name)
                if fm.get("workerRole") == "foreman":
                    foremen.append(wdir.name)
    if len(foremen) != 1:
        errors.append(f"{label}/workers: expected exactly one foreman worker, found {foremen}")

    auto_dir = factory_dir / "automations"
    enabled_count = 0
    if not auto_dir.is_dir() or auto_dir.is_symlink():
        errors.append(f"{label}/automations: missing directory")
    else:
        for adir in sorted(p for p in auto_dir.iterdir() if not p.name.startswith(".")):
            if not adir.is_dir() or adir.is_symlink():
                errors.append(f"{label}/automations/{adir.name}: must be a real directory")
                continue
            files = [p.name for p in sorted(adir.iterdir()) if not p.name.startswith(".")]
            if files != ["automation.md"]:
                errors.append(f"{label}/automations/{adir.name}: must contain only automation.md")
                continue
            amd = adir / "automation.md"
            if amd.is_symlink():
                errors.append(f"{label}/automations/{adir.name}/automation.md: symlink not allowed")
                continue
            fm, fm_errs = _parse_frontmatter(amd)
            errors.extend(fm_errs)
            if fm is None:
                continue
            extra = set(fm) - ALLOWED_AUTOMATION_KEYS
            if extra:
                errors.append(f"{label}/automations/{adir.name}: unsupported keys {sorted(extra)}")
            wname = fm.get("worker")
            if wname is not None and wname not in worker_names:
                errors.append(f"{label}/automations/{adir.name}: unknown worker {wname!r}")
            triggers = fm.get("triggers")
            if not isinstance(triggers, list) or not triggers:
                errors.append(f"{label}/automations/{adir.name}: triggers must be a non-empty list")
                continue
            seen_names: set[str] = set()
            for trig in triggers:
                if not isinstance(trig, dict):
                    errors.append(f"{label}/automations/{adir.name}: trigger must be a mapping")
                    continue
                t_extra = set(trig) - ALLOWED_TRIGGER_KEYS
                if t_extra:
                    errors.append(f"{label}/automations/{adir.name}: unsupported trigger keys {sorted(t_extra)}")
                if trig.get("provider") != "schedule" or trig.get("event") != "cron_fired":
                    errors.append(
                        f"{label}/automations/{adir.name}: foreman-cf supports only schedule/cron_fired triggers"
                    )
                sched = trig.get("schedule")
                if not isinstance(sched, dict):
                    errors.append(f"{label}/automations/{adir.name}: missing schedule mapping")
                    continue
                s_extra = set(sched) - ALLOWED_SCHEDULE_KEYS
                if s_extra:
                    errors.append(f"{label}/automations/{adir.name}: unsupported schedule keys {sorted(s_extra)}")
                sname = sched.get("name")
                cron = sched.get("cron")
                if not isinstance(sname, str) or not sname.strip():
                    errors.append(f"{label}/automations/{adir.name}: schedule.name required")
                    continue
                if sname in seen_names:
                    errors.append(f"{label}/automations/{adir.name}: duplicate schedule.name {sname!r}")
                    continue
                seen_names.add(sname)
                if not isinstance(cron, str) or len(cron.split()) != 5 or not all(
                    CRON_FIELD_RE.match(part) for part in cron.split()
                ):
                    errors.append(
                        f"{label}/automations/{adir.name}/{sname}: invalid 5-field numeric UTC cron {cron!r}"
                    )
                    continue
                if fm.get("enabled") is not False:
                    enabled_count += 1
                    schedules[(adir.name, sname)] = cron

    if enabled_count == 0:
        errors.append(f"{label}: expected at least 1 enabled schedule")
    if enabled_count > max_schedules:
        errors.append(
            f"{label}: {enabled_count} enabled schedules exceeds foreman-cf limit ({max_schedules})"
        )
    return schedules, errors


def parse_dispatcher_allowlist(dispatcher_path: Path, *, repo_root: Path | None = None) -> tuple[dict[tuple[str, str], str], list[str]]:
    label = _wrangler.display_path(dispatcher_path, repo_root)
    if not dispatcher_path.is_file():
        return {}, [f"{label}: missing"]
    text = dispatcher_path.read_text(encoding="utf-8")
    out: dict[tuple[str, str], str] = {}
    for key, wf in ALLOWLIST_ENTRY_RE.findall(text):
        auto, sched = key.split("/", 1)
        out[(auto, sched)] = wf
    if not out:
        return {}, [f"{label}: could not parse WORKFLOW_ALLOWLIST entries"]
    return out, []


def collect_github_workflow_schedules(workflows_dir: Path) -> set[tuple[str, str]]:
    """Return {(workflow_filename, cron)} for all schedule triggers under .github/workflows."""
    found: set[tuple[str, str]] = set()
    if not workflows_dir.is_dir():
        return found
    for wf in sorted(workflows_dir.glob("*.yml")):
        data = yaml.safe_load(wf.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            continue
        on_block = data.get("on")
        if on_block is None:
            on_block = data.get(True)
        if not isinstance(on_block, dict):
            continue
        sched = on_block.get("schedule")
        if not isinstance(sched, list):
            continue
        for item in sched:
            if isinstance(item, dict) and isinstance(item.get("cron"), str):
                found.add((wf.name, item["cron"].strip()))
    return found


def validate_foreman_wranglers(
    dispatcher_wrangler: Path,
    coordinator_wrangler: Path,
    *,
    repo_root: Path | None = None,
) -> list[str]:
    errors: list[str] = []
    for path in (dispatcher_wrangler, coordinator_wrangler):
        errors.extend(_wrangler.wrangler_secret_looking_vars(path, repo_root=repo_root))
        errors.extend(_wrangler.wrangler_preview_urls_disabled(path, repo_root=repo_root))
        errors.extend(_wrangler.wrangler_observability_errors(path, repo_root=repo_root))

    disp_data, disp_errs = _wrangler.load_wrangler_jsonc(dispatcher_wrangler, repo_root=repo_root)
    coord_data, coord_errs = _wrangler.load_wrangler_jsonc(coordinator_wrangler, repo_root=repo_root)
    errors.extend(disp_errs)
    errors.extend(coord_errs)

    if disp_data is not None:
        label = _wrangler.display_path(dispatcher_wrangler, repo_root)
        if disp_data.get("workers_dev") is not False:
            errors.append(f"{label}: workers_dev must be false (private service Worker only)")
        if disp_data.get("main") != "dispatcher.js":
            errors.append(f"{label}: main must be 'dispatcher.js'")

    if coord_data is not None:
        label = _wrangler.display_path(coordinator_wrangler, repo_root)
        if coord_data.get("workers_dev") is not False:
            errors.append(f"{label}: workers_dev must be false (no public fetch route)")
        vars_obj = coord_data.get("vars") or {}
        if vars_obj.get("EXECUTOR") != "service":
            errors.append(f"{label}: vars.EXECUTOR must be 'service'")
        services = coord_data.get("services") or []
        disp_name = disp_data.get("name") if isinstance(disp_data, dict) else None
        if not any(
            isinstance(s, dict)
            and s.get("binding") == "RUNNER"
            and (disp_name is None or s.get("service") == disp_name)
            for s in services
        ):
            errors.append(
                f"{label}: services must bind RUNNER to dispatcher Worker {disp_name!r}"
            )
        workflows = coord_data.get("workflows") or []
        if not any(
            isinstance(w, dict)
            and w.get("binding") == "FACTORY_RUN"
            and w.get("class_name") == "FactoryRun"
            for w in workflows
        ):
            errors.append(f"{label}: workflows must bind FACTORY_RUN -> FactoryRun")
        crons = (coord_data.get("triggers") or {}).get("crons")
        if crons != ["* * * * *"]:
            errors.append(f"{label}: triggers.crons must be ['* * * * *']")

    return errors


def validate_deploy_foreman_workflow(
    workflow_path: Path, *, repo_root: Path | None = None
) -> list[str]:
    label = _wrangler.display_path(workflow_path, repo_root)
    if not workflow_path.is_file():
        return [f"{label}: missing"]
    text = workflow_path.read_text(encoding="utf-8")
    errors: list[str] = []
    if re.search(r"(?m)^\s*pull_request(_target)?:", text):
        errors.append(f"{label}: must not trigger on pull_request / pull_request_target")
    if re.search(r"(?m)^\s*workflow_run:", text):
        errors.append(f"{label}: must not use workflow_run (fork-risk)")
    for needle in (
        "environment: production",
        "contents: read",
        "needs:",
        "deploy_cloudflare_gates.sh",
        "CLOUDFLARE_API_TOKEN",
        "foreman_cf_build.sh",
        "cloudflare/wrangler-action@",
        "wrangler.dispatcher.jsonc",
        "wrangler.coordinator.jsonc",
    ):
        if needle not in text:
            errors.append(f"{label}: missing required {needle!r}")
    if re.search(r"(?i)(setup-node|\bnpm\b|\bpnpm\b|\byarn\b|\bnpx\b)", text):
        errors.append(f"{label}: must not invoke Node package managers (zero-Node gate)")
    return errors


def validate_foreman_cf(
    factory_yaml: dict,
    *,
    factory_root: Path,
    repo_root: Path,
) -> list[str]:
    x_pstack = factory_yaml.get("x-pstack") or {}
    cfg = x_pstack.get("foremanCf")
    if cfg is None:
        return ["x-pstack.foremanCf: required"]
    if not isinstance(cfg, dict):
        return ["x-pstack.foremanCf: must be a mapping"]

    errors: list[str] = []
    for key in (
        "docs",
        "pin",
        "dispatcher",
        "dispatcherTests",
        "coordinatorWrangler",
        "dispatcherWrangler",
        "buildScript",
        "tests",
    ):
        rel = cfg.get(key)
        if not rel or not (factory_root / rel).is_file():
            errors.append(
                f"x-pstack.foremanCf.{key}: missing {rel}"
                if rel
                else f"x-pstack.foremanCf.{key}: required"
            )

    wf_rel = cfg.get("workflow")
    wf_path = repo_root / wf_rel if isinstance(wf_rel, str) and wf_rel else None
    if wf_path is None or not wf_path.is_file():
        errors.append(f"x-pstack.foremanCf.workflow: missing {wf_rel}")
    else:
        errors.extend(validate_deploy_foreman_workflow(wf_path, repo_root=repo_root))

    pin_rel = cfg.get("pin")
    if isinstance(pin_rel, str):
        errors.extend(validate_pin(factory_root / pin_rel, repo_root=repo_root))

    factories_root = cfg.get("factoriesRoot")
    factory_name = cfg.get("factoryName")
    max_schedules = cfg.get("maxSchedules", 10)
    v02_schedules: dict[tuple[str, str], str] = {}
    if isinstance(factories_root, str) and isinstance(factory_name, str):
        v02_schedules, v02_errs = parse_v02_schedules(
            factory_root / factories_root / factory_name,
            repo_root=repo_root,
            max_schedules=max_schedules if isinstance(max_schedules, int) else 10,
        )
        errors.extend(v02_errs)
    else:
        errors.append("x-pstack.foremanCf: factoriesRoot and factoryName required")

    disp_rel = cfg.get("dispatcher")
    allowlist: dict[tuple[str, str], str] = {}
    if isinstance(disp_rel, str):
        allowlist, allow_errs = parse_dispatcher_allowlist(
            factory_root / disp_rel, repo_root=repo_root
        )
        errors.extend(allow_errs)

    if v02_schedules and allowlist:
        if set(v02_schedules) != set(allowlist):
            only_v02 = sorted(set(v02_schedules) - set(allowlist))
            only_disp = sorted(set(allowlist) - set(v02_schedules))
            errors.append(
                f"x-pstack.foremanCf: v0.2.0 schedules and dispatcher.js allowlist diverged "
                f"(only_v02={only_v02}, only_dispatcher={only_disp})"
            )

    # Check factory.yaml schedules list matches v0.2.0 + allowlist + .github/workflows/*.yml.
    yaml_scheds = cfg.get("schedules")
    if not isinstance(yaml_scheds, list) or not yaml_scheds:
        errors.append("x-pstack.foremanCf.schedules: must be a non-empty list")
    else:
        yaml_map: dict[tuple[str, str], tuple[str, str]] = {}
        for item in yaml_scheds:
            if not isinstance(item, dict):
                errors.append("x-pstack.foremanCf.schedules: entries must be mappings")
                continue
            auto = item.get("automation")
            sname = item.get("schedule")
            cron = item.get("cron")
            wf = item.get("workflow")
            if not all(isinstance(v, str) and v for v in (auto, sname, cron, wf)):
                errors.append(f"x-pstack.foremanCf.schedules: invalid entry {item!r}")
                continue
            if not (repo_root / wf).is_file():
                errors.append(f"x-pstack.foremanCf.schedules: missing workflow {wf}")
            yaml_map[(auto, sname)] = (cron, Path(wf).name)

        if v02_schedules and {k: v[0] for k, v in yaml_map.items()} != v02_schedules:
            errors.append(
                "x-pstack.foremanCf.schedules: must match v0.2.0 automation crons exactly"
            )
        if allowlist and {k: v[1] for k, v in yaml_map.items()} != allowlist:
            errors.append(
                "x-pstack.foremanCf.schedules: workflow targets must match dispatcher.js allowlist"
            )

        wf_schedules = collect_github_workflow_schedules(repo_root / ".github" / "workflows")
        foreman_pairs = {(wf_name, cron) for cron, wf_name in yaml_map.values()}
        if wf_schedules != foreman_pairs:
            missing = sorted(wf_schedules - foreman_pairs)
            extra = sorted(foreman_pairs - wf_schedules)
            errors.append(
                f"x-pstack.foremanCf.schedules: drifted from .github/workflows/*.yml crons "
                f"(missing_in_foreman={missing}, extra_in_foreman={extra})"
            )

    disp_w = cfg.get("dispatcherWrangler")
    coord_w = cfg.get("coordinatorWrangler")
    if isinstance(disp_w, str) and isinstance(coord_w, str):
        errors.extend(
            validate_foreman_wranglers(
                factory_root / disp_w,
                factory_root / coord_w,
                repo_root=repo_root,
            )
        )

    gate_ids = {
        g.get("id")
        for g in (x_pstack.get("verificationGates") or [])
        if isinstance(g, dict)
    }
    if "foreman-cf-scheduler" not in gate_ids:
        errors.append("x-pstack.verificationGates: missing foreman-cf-scheduler entry")

    return errors
