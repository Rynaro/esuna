---
{
  "spec": "engram/1.0",
  "name": "esuna-feature-criteria",
  "id": "egr_f1202a01",
  "version": 1,
  "intent": {
    "does": "Write or audit an Esuna GitHub issue or feature specification with EARS criteria, stable acceptance IDs, and corresponding verification steps.",
    "use_when": "Proposing a feature, drafting a roadmap issue, or tracing each acceptance ID to test evidence.",
    "not_when": "The issue already specifies the accepted contract and the immediate task is a concrete pipeline, archive, filter, host, or measurement investigation."
  },
  "risk": {
    "filesystem": "read-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "ramza-ears-lint"
      ]
    },
    "network": {
      "mode": "none",
      "destinations": []
    },
    "secrets": "none"
  },
  "routing": {
    "positive": [
      "write EARS criteria for a new Esuna feature",
      "map Esuna PR checks to acceptance criteria",
      "review coverage of Esuna roadmap blockers"
    ],
    "negative": [
      "reproduce FIFO head behavior",
      "add a TOML filter fixture",
      "inspect Claude hook readiness"
    ],
    "body_digest": "d75391f26055cf9121ad4398620302bc003680fc0ed8edde79b6d4565c6fb3a4"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "d75391f26055cf9121ad4398620302bc003680fc0ed8edde79b6d4565c6fb3a4"
    }
  }
}
---
## Procedure
1. For a new GitHub issue or Esuna feature proposal, draft a spec with stable acceptance IDs and testable outcomes. Start with the supplied issue text and [the project readiness gates](../../docs/ROADMAP.md). Use [issue #17](https://github.com/Rynaro/esuna/issues/17) to identify the owning issue. Use the [roadmap issue template](../../.github/ISSUE_TEMPLATE/roadmap.md). Preserve existing criterion IDs and dependency order. Allocate a new issue-specific prefix for new criteria. Check uniqueness across the tracker and its sub-issues.
2. Write one observable `THEN` per criterion, with `GIVEN` for necessary setup. Pick `WHEN` for events, `WHILE` for continuing states, `IF` for unwanted behavior, or `WHERE` for an optional context. Ubiquitous criteria need no trigger. Keep design choices in implementation notes.
3. Add `VERIFY` with a reproducible command or test name and a specific expected observation. Prefer an independent oracle and an end-to-end CLI or hook entry point. Give a regression a failing baseline and distinguish a new passing control. Include applicable negative cases such as no-match, caps, malformed input or refusal.
4. Run `.eidolons/ramza/bin/ramza-ears-lint ISSUE_FILE` if the Eidolons checker is installed. Review global ID uniqueness separately. Link the executed evidence to the relevant acceptance ID in the handoff. Distinguish planned, failed, passed and unavailable checks. Keep 1.0 readiness on hold until P0 and P1 acceptance evidence is complete.
5. For [#18](https://github.com/Rynaro/esuna/issues/18), `AC-PIPE-01` concerns the first line arriving before a FIFO writer closes. Use an acknowledgement-controlled writer and record the exact stdout bytes received before acknowledgement. A writer that closes immediately can make a buffering regression look correct.
6. Return the issue, its dependencies, criterion-to-test mapping, baseline observations, and the one command needed to rerun each check. Keep unrelated roadmap edits out of the handoff.

## Pitfalls
- An acceptance assertion that only says a feature works cannot distinguish a regression from a missing fixture.

## Examples
+ "write EARS criteria for a new Esuna feature"
- "reproduce FIFO head behavior"
