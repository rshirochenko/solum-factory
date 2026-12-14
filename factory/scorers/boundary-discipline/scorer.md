---
name: boundary-discipline
description: Grades validation/error handling at system boundaries vs pure internals.
stages:
  - architect
  - implement
passingScore: 0.7
samplingRate: 50
labels:
  - value: disciplined
    score: 1.0
    description: Parse/validate at edges; trust internal types; business logic stays pure.
  - value: leaky
    score: 0.4
    description: Mixed validation inside domain logic or unchecked external data.
  - value: unboundaried
    score: 0.0
    description: External input trusted deep inside; errors unstructured.
---
# Boundary discipline

Apply `principle-boundary-discipline` and `principle-type-system-discipline`.
JSON request bodies, env, and HTTP errors belong at the Axum/Vite edges.
