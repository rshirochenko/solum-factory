---
displayName: Daily dependency security scan
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: daily
      cron: "20 6 * * *"
---
Dispatch .github/workflows/security.yml on main with open_issues=true to run cargo-deny and cargo-audit.
