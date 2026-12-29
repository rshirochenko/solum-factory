---
displayName: Planted-defect canary
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: daily
      cron: "30 5 * * *"
  - provider: schedule
    event: cron_fired
    schedule:
      name: weekly-e2e
      cron: "0 9 * * 1"
---
Dispatch .github/workflows/canary.yml on main with mode=daily (daily gate check) or mode=e2e (weekly draft canary PR).
