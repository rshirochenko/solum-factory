---
displayName: Weekly agent evals
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: weekly
      cron: "0 7 * * 1"
---
Dispatch .github/workflows/agent-evals.yml on main to run structural agent evals.
