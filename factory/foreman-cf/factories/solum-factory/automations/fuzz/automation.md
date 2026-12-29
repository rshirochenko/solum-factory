---
displayName: Nightly libFuzzer matrix
worker: dispatcher
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      name: nightly
      cron: "17 6 * * *"
---
Dispatch .github/workflows/fuzz.yml on main with mode=nightly to run the 10-minute libFuzzer matrix.
