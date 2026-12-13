---
name: encode-lessons
description: Grades whether durable mistakes were encoded structurally after the run.
stages:
  - learn
passingScore: 0.6
samplingRate: 100
labels:
  - value: encoded
    score: 1.0
    description: Lessons landed as architecture/types/lint/test, or explicit none with reason.
  - value: prose-only
    score: 0.4
    description: Lessons written as docs/comments without enforcement.
  - value: ignored
    score: 0.0
    description: Repeated mistakes left unaddressed with no none justification.
---
# Encode lessons in structure

Apply `principle-encode-lessons-in-structure`, `reflect`, and `correct`.
Prefer making the next agent unable to repeat the mistake.
