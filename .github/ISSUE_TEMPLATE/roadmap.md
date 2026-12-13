---
name: Roadmap issue with EARS criteria
about: Propose a scoped roadmap change with verifiable acceptance criteria
title: "[roadmap] "
---

## Problem and evidence

Describe the user problem and the behavior or evidence that motivates this work. Link a reproducible example, benchmark, or related issue.

## Scope and dependencies

Describe the expected change, affected workflows, and any issue dependencies. Keep implementation details separate from acceptance criteria unless they are part of the required outcome.

## Acceptance criteria

Write one independently verifiable requirement per block using the EARS forms in [the roadmap tracker](https://github.com/Rynaro/esuna/issues/17). Use `WHEN` for an event, `WHILE` for a continuing state, `IF` for unwanted behavior, and `WHERE` for an operating context. A ubiquitous requirement needs no condition. Each block needs one `THEN` assertion and a non-empty `VERIFY` command or test name. Replace `TEMPLATE` in each criterion ID with a short issue-specific prefix so IDs remain unique across the roadmap issue corpus. Split compound assertions into separate criteria.

### AC-TEMPLATE-01 (event-driven)
GIVEN the relevant Esuna setup
WHEN the specified event occurs
THEN Esuna shall produce the expected observable result
VERIFY: `cargo test <test-name>`

## Completion checks

- [ ] Regression tests cover the reported behavior.
- [ ] The listed verification commands pass.
- [ ] User-facing documentation reflects any changed behavior or limits.
