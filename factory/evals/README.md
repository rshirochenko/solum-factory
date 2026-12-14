# Factory agent evals

Structural evaluations of agent rules, skills, and prompts.

```bash
python3 factory/scripts/agent_evals.py
python3 -m unittest factory.scripts.test_agent_evals -v
# from factory/scripts:
cd factory/scripts && python3 -m unittest test_agent_evals -v
```

Weekly CI: `.github/workflows/agent-evals.yml`. See `factory/docs/HERMETIC_BUILDS.md`.
