---
name: minimize-reader-load
description: Grades whether the resulting code is easy to trace with low hidden state.
stages:
  - review
passingScore: 0.7
samplingRate: 50
labels:
  - value: clear
    score: 1.0
    description: Few layers, obvious ownership, small mutable scope.
  - value: tangled
    score: 0.4
    description: One-caller wrappers or scattered state force re-reading.
  - value: opaque
    score: 0.0
    description: Hidden indirection blocks review of the actual change.
---
# Minimize reader load

Apply `principle-minimize-reader-load`. Prefer collapsing needless wrappers and
keeping the ping-pong data path obvious from handler → JSON → UI.
