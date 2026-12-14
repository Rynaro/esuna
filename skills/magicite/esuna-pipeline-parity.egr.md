---
{
  "spec": "engram/1.0",
  "name": "esuna-pipeline-parity",
  "id": "egr_f1202a02",
  "version": 1,
  "intent": {
    "does": "Check that automatic shell rewrites and esuna --then preserve pipeline timing, exact streams, and upstream failure status.",
    "use_when": "A change affects esuna --then, automatic hooks, first output, early consumers, or propagation of an upstream failure.",
    "not_when": "The work concerns hook installation or doctor readiness, or a direct filter that runs outside a shell pipeline."
  },
  "risk": {
    "filesystem": "write-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "cargo",
        "esuna",
        "sh",
        "python3",
        "git",
        "head",
        "grep",
        "cat"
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
      "reproduce Esuna auto rewritten FIFO head hanging",
      "test native versus hooked shell exit and SIGPIPE behavior",
      "add shell rewrite passthrough parity fixtures"
    ],
    "negative": [
      "diagnose Claude disableAllHooks readiness",
      "add JSONL archive pagination",
      "tune direct numbered search sampling"
    ],
    "body_digest": "f057649566f65a281d339b33e00bea0e57f3832886cc7ef2cdc128491690f1c6"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "f057649566f65a281d339b33e00bea0e57f3832886cc7ef2cdc128491690f1c6"
    }
  }
}
---
## Procedure
1. Read [the hook contracts](../../docs/HOOKS.md), [#18](https://github.com/Rynaro/esuna/issues/18) and [#23](https://github.com/Rynaro/esuna/issues/23). Trace [rewrite eligibility](../../src/rewrite.rs), [pipeline execution](../../src/pipe.rs) and [child capture](../../src/exec.rs). Start with `cargo test --locked --offline --test pipe --test hooks_e2e`.
2. In an isolated temporary directory, run the same fixture through the native shell and the applicable host hook. Inspect CLI eligibility separately. For the finite control, `esuna rewrite -- 'git diff | head -50'` should emit `esuna --then 'head -50' git diff` with exit 3. Capture the status explicitly since a successful replacement is nonzero. Use a Claude or Cursor fixture that actually emits the replacement as the host positive control. Run its returned command with the same shell, inputs and environment. A silent Codex pipeline case exercises a different host policy. For a declined rewrite, require exit 1 and empty rewrite stdout. For an otherwise allowed fixture, check that the declined rewrite leaves the native command path available. Use the host fixture shape in [hook tests](../../tests/hooks_e2e.rs). An explicit deny or malformed input leaves the original command untouched. A Claude ask case may still emit updated input without a permission decision. Assert that no path upgrades the host's permission verdict.
3. Define the oracle per fixture before running it. Compare stdout and stderr separately as bytes, shaper-visible stdout and statuses. Cover quoting, NUL or invalid UTF-8, failing producers, and signals. Exercise the default with `ESUNA_PIPE_STATUS` unset and compare it with `ESUNA_PIPE_STATUS=shell` when applicable. Document allowed compaction or archive effects. Measure first output and termination as separate observations.
4. Use a synthetic FIFO producer for early `head -n 1`, `head -c 1` and `grep -m 1` cases. Have the producer write the data, keep the FIFO open, and wait for an explicit acknowledgement from the reader. Verify the exact expected bytes before that acknowledgement. For early termination, pace further writes and require completion before the harness closes the writer. Include a finite supported pipeline as a positive rewrite control.
5. Use an outer deadline and close descriptors, terminate and reap owned children, and remove the fixture directory on both success and failure. Inject one mismatch into a differential fixture to prove its error identifies the fixture and observation.
6. Hand back each command path, status mode, exact byte comparison and deadline outcome. Describe whether the candidate streams compatibly or declines the unsafe rewrite. On 0.15.0 an automatically rewritten `cat event-feed | head -n 1` can wait for FIFO EOF. Require the #18 and #23 regression evidence before recommending release.

## Pitfalls
- A finite input that closes immediately cannot reveal the delay in an automatic rewrite that waits for EOF.

## Examples
+ "reproduce Esuna auto rewritten FIFO head hanging"
- "diagnose Claude disableAllHooks readiness"
