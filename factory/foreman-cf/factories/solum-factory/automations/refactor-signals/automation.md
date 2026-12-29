---
displayName: Weekly refactor signals
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: weekly
      cron: "0 7 * * 1"
---
Dispatch .github/workflows/refactor-signals.yml on main to refresh the refactor-signals.json artifact.
