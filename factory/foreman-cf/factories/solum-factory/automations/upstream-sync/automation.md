---
displayName: Upstream sync check
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: daily
      cron: "0 2 * * *"
---
Dispatch .github/workflows/upstream-sync.yml on main to check weave-os/router for unported deltas.
