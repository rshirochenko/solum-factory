---
name: prove-it-works
description: Grades whether verification proved the real artifact, not a proxy.
stages:
  - verify
passingScore: 0.7
samplingRate: 100
labels:
  - value: proven
    score: 1.0
    description: Real services exercised; evidence retained; plan surface matched.
  - value: partial
    score: 0.5
    description: Some checks ran but wrong surface or missing retained evidence.
  - value: unproven
    score: 0.0
    description: Claims without driving the real path, or inconclusive treated as pass.
---
# Prove it works

Pass only when the verifier drove the surface named by frame/architect (HTTP and/or UI),
captured command/response evidence, and did not equate "it compiles" with done.
Fail inconclusive or wrong-surface claims.
