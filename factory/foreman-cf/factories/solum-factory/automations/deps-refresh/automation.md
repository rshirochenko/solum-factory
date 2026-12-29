---
displayName: Weekly dependency freshness
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: weekly
      cron: "0 8 * * 1"
---
Dispatch .github/workflows/deps-refresh.yml on main to check crates, toolchain, Actions, Wrangler, and upstream watermark.
