---
displayName: Weekly full mutation testing
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: weekly
      cron: "15 6 * * 1"
---
Dispatch .github/workflows/mutants.yml on main with mode=full to run cargo-mutants threshold checks.
