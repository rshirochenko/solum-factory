#!/usr/bin/env python3
"""Offline unit tests for scripts/foreman_cf_gate.py (stdlib unittest)."""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

import yaml

FACTORY_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = FACTORY_ROOT.parent


def _load_gate():
    gate_path = Path(__file__).resolve().parent / "foreman_cf_gate.py"
    spec = importlib.util.spec_from_file_location("foreman_cf_gate", gate_path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {gate_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_gate = _load_gate()


class LiveRepoForemanCfTests(unittest.TestCase):
    def test_repo_foreman_cf_is_valid(self) -> None:
        fy = yaml.safe_load((FACTORY_ROOT / "factory.yaml").read_text(encoding="utf-8"))
        errs = _gate.validate_foreman_cf(fy, factory_root=FACTORY_ROOT, repo_root=REPO_ROOT)
        self.assertEqual(errs, [])

    def test_repo_has_ten_enabled_schedules(self) -> None:
        scheds, errs = _gate.parse_v02_schedules(
            FACTORY_ROOT / "foreman-cf" / "factories" / "solum-factory",
            repo_root=REPO_ROOT,
        )
        self.assertEqual(errs, [])
        self.assertEqual(len(scheds), 10)


class PinValidationTests(unittest.TestCase):
    def test_rejects_unpinned_branch_ref(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "pin.json"
            p.write_text(
                json.dumps(
                    {
                        "repository": "rshirochenko/foreman-cf",
                        "url": "https://github.com/rshirochenko/foreman-cf.git",
                        "ref": "main",
                        "spec_version": "0.2.0",
                        "wasm_bindgen_version": "0.2.105",
                        "wasm_bindgen_linux_x86_64_sha256": "a" * 64,
                        "max_schedules": 10,
                    }
                ),
                encoding="utf-8",
            )
            errs = _gate.validate_pin(p)
            self.assertTrue(any("40-char" in e for e in errs))


class WranglerHardeningTests(unittest.TestCase):
    def test_rejects_public_workers_dev_on_foreman_workers(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp) / "wrangler.dispatcher.jsonc"
            c = Path(tmp) / "wrangler.coordinator.jsonc"
            obs = {
                "enabled": True,
                "head_sampling_rate": 1,
                "logs": {"enabled": True},
                "traces": {"enabled": True},
            }
            d.write_text(
                json.dumps(
                    {
                        "name": "solum-foreman-dispatcher",
                        "main": "dispatcher.js",
                        "workers_dev": True,
                        "preview_urls": False,
                        "observability": obs,
                    }
                ),
                encoding="utf-8",
            )
            c.write_text(
                json.dumps(
                    {
                        "name": "solum-foreman",
                        "main": ".build/foreman-cf/bridge/index.js",
                        "workers_dev": False,
                        "preview_urls": False,
                        "observability": obs,
                        "vars": {"EXECUTOR": "service"},
                        "services": [{"binding": "RUNNER", "service": "solum-foreman-dispatcher"}],
                        "workflows": [{"binding": "FACTORY_RUN", "class_name": "FactoryRun", "name": "solum-foreman-run"}],
                        "triggers": {"crons": ["* * * * *"]},
                    }
                ),
                encoding="utf-8",
            )
            errs = _gate.validate_foreman_wranglers(d, c)
            self.assertTrue(any("workers_dev must be false" in e for e in errs))


class DeployWorkflowSecurityTests(unittest.TestCase):
    def test_rejects_pull_request_trigger_and_npm(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            wf = Path(tmp) / "deploy-foreman.yml"
            wf.write_text(
                "name: bad\non:\n  pull_request:\njobs:\n  deploy:\n    steps:\n      - run: npm ci\n",
                encoding="utf-8",
            )
            errs = _gate.validate_deploy_foreman_workflow(wf)
            self.assertTrue(any("pull_request" in e for e in errs))
            self.assertTrue(any("zero-Node" in e for e in errs))


if __name__ == "__main__":
    unittest.main()
