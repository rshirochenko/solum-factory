---
displayName: Live Worker smoke
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: daily
      cron: "15 6 * * *"
---
Dispatch .github/workflows/live-worker-smoke.yml on main to smoke-test https://solum-router.rshirochenko.workers.dev.
