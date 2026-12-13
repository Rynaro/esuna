# Esuna delivery roadmap

**Date** 2026-12-12 · **Baseline** [`050cbe2`](https://github.com/Rynaro/esuna/tree/050cbe297d3bcbd8290de1449d60d6020fac2cd1) · **Evidence and source links** [Competitive landscape](research/2026-12-12-competitive-landscape.md)

## Direction

Build Esuna around a reliable first command result and exact, bounded recovery. Protect command bytes and behavior before adding more automatic transformations. Select the next feature from evidence that agents need it and that it improves completed work, elapsed time, or observed provider cost.

The December 11 blueprint is a useful historical checklist. Much of its parity backlog is already implemented. At this baseline Esuna has 34 built-in filters, schema-v2 stages, failure-first output budgets, selected pipeline support, project filter trust, four host integrations, an installer and doctor, local history and discovery, bounded redacted archives, indexed overflow search, repeat collapse, and JSON evaluation output. Avoid scheduling these items as new work. See the [filter guide](FILTERS.md), [CLI reference](REFERENCE.md), [hook guide](HOOKS.md), and [evaluation guide](../evals/README.md).

Two local experiments identified Stage 1 defects at the pre-fix baseline. Wrapped `cat` changed a non-UTF-8 byte and did not archive the original. A capped indexed query exited successfully while omitting its match. On a separate 3,000-line synthetic search, `recall --grep` returned the requested 117-byte line. Stage 1 now preserves unsafe command output, provides a direct bypass, and keeps a complete query match inside the output cap or reports that it was omitted.

For an operator who knows the search term, use the native scoped command when the original file is stable, such as `rg -n LARK731 events.log`. In the same synthetic run, `esuna recall <hash> --grep LARK731` returned the exact matching line from the archive. The indexed query can return a larger chunk. With an explicit `--max-bytes 500`, it exited successfully while cutting off the match. These are current command behaviors. See the [competitive research](research/2026-12-12-competitive-landscape.md).

## Delivery order

Effort figures below are planning estimates for engineering work, not promises. Each stage has a stop condition. Do not start paid trials until output fidelity and host-visible behavior have been checked.

| Stage | Proposed effort | Result and decision |
|---|---:|---|
| 1. Repair bytes and bounded recovery | Complete | Preserve bytes on disabled and unsafe-output paths. Make capped query output retain its match or say clearly that the match is absent. Keep existing archive, redaction, and trust rules. |
| 2. Verify first-view diagnostic evidence | About 3–5 engineer-days | Measure the shipped Jest filter against held-out long failures. Only if required values disappear, prototype a bounded, opt-in path for a recognized reporter. |
| 3. Measure complete tasks | About 5–8 engineer-days for harness and pilot | Compare host-native behavior, Esuna, targeted native commands, and a small set of pinned peers on identical tasks. Report verified solves, evidence, cost, and time separately. |
| 4. Select one expansion | About 3–8 engineer-days per experiment | Use measured demand to choose a structured formatter, bounded streaming, or one host-native recovery integration. Ship only a candidate that clears the decision gates below. |

### Stage 1 — bytes, status, and recovery

**Complete.** Tests cover stdout and stderr independently, invalid UTF-8, NUL bytes, a disabled direct command, a Unix signal status, and a `--then` shaper receiving unfiltered bytes. When either captured stream contains invalid UTF-8 or NUL, Esuna passes both streams through unchanged and skips filtering, history, and archive storage. Set `ESUNA_DISABLED=1` or `true` in Esuna's environment to bypass direct command filtering and storage. The existing shaper still runs and the configured pipeline status rule still applies. These changes do not alter permissions or expand pipeline recognition.

For queries, the byte cap includes all successful response output, including headers and notices or serialized JSON. When a hit needs a shorter preview, rendering prioritizes complete matching lines over optional context and secondary hits. If no matching line fits, query exits 1 with empty stdout and a bounded stderr recovery hint when one fits. The existing `recall --grep` and indexed archive remain the retrieval paths. No archive format changed. The execution behavior is implemented in [`src/exec.rs`](../src/exec.rs), and bounded query rendering is in [`src/overflow.rs`](../src/overflow.rs).

Start with the existing relevant suites. These are CI targets, not newly proposed test names.

```sh
cargo test --locked --test cli --test overflow --test hooks_e2e
cargo test --locked --test budget --test live_filters --test eval_suite
cargo test --locked
```

Stage 1 gate passed for the tested cases. The wrapper does not claim general losslessness for text transformations. Unsafe-to-decode output passes through unchanged.

### Stage 2 — first-view failure evidence

The current budget logic preserves recognized failure markers, locations, identifiers, and nearby lines, but it does not guarantee that every multiline assertion’s expected and received values remain grouped. A local synthetic Jest-style probe produced two failing suites with distinct expected/received schedule values. Each changed pair was surrounded by eight unchanged object rows on either side. Esuna kept both suite names and source frames while omitting both value pairs. At that size it displayed 1,356 bytes from 2,931 raw bytes. A replay reported zero fidelity violations. This probe used a local stand-in command and did not run Jest.

For a reconstructable fixture, emit two stderr blocks with `FAIL src/shipping.test.js` / `● shipping › retains delivery window` and `FAIL src/billing.test.js` / `● billing › retains payment schedule`. Each block has `expect(received).toEqual(expected)`, `- Expected  - 1`, `+ Received  + 1`, an `Object {` diff, eight unchanged `setting NN` rows before and eight after an adjacent changed `schedule` pair, and its own `at Object.toEqual (src/NAME.test.js:LINE:21)` frame. Use `monday dawn` → `tuesday dusk` in the shipping block and `friday noon` → `sunday night` in billing. Append 18 coverage rows and a two-suite/two-test failing summary. The budget logic is in [`src/budget.rs`](../src/budget.rs), and the current filter is [`filters/jest.toml`](../filters/jest.toml). The replay validation currently lives in [`src/eval.rs`](../src/eval.rs). More probe context appears in the [competitive research](research/2026-12-12-competitive-landscape.md).

First add a typed evidence check to the offline evaluation. For every known assertion, require the test identity, expected value, received value, and location to appear together in the first result or in a specifically scored recovery. Then run the shipped filter against generated cases with values at varying positions and distances, multiple suites, repeated unchanged rows, long file lists, and host-like output caps. Include held-out fixtures so a new filter is not tuned to the visible answer key.

Only if the shipped filter misses task-relevant values should a candidate formatter be built. Keep its scope to one recognized Jest reporter and an explicit opt-in initially. Select verbatim assertion blocks with their test title and source frame, retain current protected markers, and apply a cap only after ensuring every selected block is complete. Leave unknown reporters and formats on the existing path. Do not invent, summarize, or synthesize failure values. Compare full recovery and the candidate’s first response to ensure the candidate avoids a follow-up without hiding other required failures. If the existing filter passes held-out tasks under actual host limits, close this item without a new parser.

### Stage 3 — fair task-level comparisons

The 14 replay scenarios reproduce 525,736 raw bytes and 51,284 displayed bytes, yet four scenarios provide 92.85% of all bytes saved. All 14 provider verdicts are `not recorded`. This suite checks its fixed fixtures. Provider billing and solve improvement remain unmeasured. The earlier two-task pilot is too small to establish savings. Details and external comparisons are in the [competitive research](research/2026-12-12-competitive-landscape.md).

Build an early no-provider screen around six task families: a small terse success, large failing test output, broad and targeted search, large read, repeated read after a fresh context, and long-running command with a decisive middle diagnostic. Include known search keys, initially unknown keys, and an archived output that cannot safely be rerun. Use fixed hidden answer keys and verified completion checks. The Esuna arm receives the same initial task information as native. Add the targeted native command as an efficiency ceiling only when its search term or path is known to every compared arm.

For each task, compare pinned host-native behavior, the Esuna baseline at a pinned commit, a proposed candidate, and native scoped search where applicable. A small competitive set can use RTK v1.3.0 with the edition specified, tokf v0.2.55, and one compatible recovery tool such as TokenSaver. Compare only command and host combinations supported by the tool, with identical original arguments, working tree, environment, color settings, shell, and native output limits. Record each tool and host version. See the [competitive research](research/2026-12-12-competitive-landscape.md).

Measure the output at three points when available: child command, Esuna result, and host-visible model result. Score exact required facts in the first view and after one recovery call. Record verified success, misses, exit status, retries and failed attempts, tool and model turns, time to first useful evidence, total elapsed time, and provider usage buckets, including new uncached input, cache reads and writes, and output under the model’s accounting semantics. Separate observed usage from estimates and invoice cost. Count all attempt costs in cost per verified solve. Keep cold and warm cache results separate, reset the task sandbox and session between runs, pin host, model and effort, and randomize arm order in matched blocks. Measure the extra hook instructions, tools, and schemas on short tasks that do not use them. Host hook contracts differ, so record the native host alone and host-plus-Esuna explicitly.

Use five matched randomized blocks per task for the initial pilot. For the screening signal, seek either a 15 percentage-point increase in complete first-view answers or one fewer unnecessary follow-up call per eligible task, while preserving all required evidence. This is a pilot selection threshold, not a release claim. If a candidate looks promising, predeclare the task set, confirmatory sample size, cache strata, run policy, and spend cap before testing. Five blocks estimate early variation but do not support a broad claim by themselves. Report every failure and per-task result. If usage is unavailable, mark cost as unknown. If the predeclared sample is too uncertain, report inconclusive and gather more data only under the stated cap.

Compute cost per verified solve as the sum of provider cost for every attempt, including failed attempts and retries, divided by verified solves. Compute elapsed time per verified solve the same way, including failed-attempt time. Use matched task-cluster bootstrap intervals for the comparisons so repeated runs of the same task remain grouped. A confirmatory candidate gate requires all protected semantic and byte checks to pass, the lower 95% confidence bound for the verified-success difference to stay above −5 percentage points, and either the upper 95% cost-per-solve ratio to be at or below 0.95 or the time-per-solve ratio at or below 0.90. Keep the other metric within 1.05 and show evidence misses separately. These are proposed thresholds. Do not promote a candidate with zero verified solves or missing usage behind a cost claim.

Define parity for a named, supported workflow by comparing Esuna with host-native behavior and each named peer on that same workflow. Require verified success within the −5 percentage-point bound, preservation of required evidence, and cost and time per verified solve within 1.05 of each comparison arm. Define an Esuna advantage when it meets the same quality conditions and clears the 0.95 cost ratio or 0.90 time ratio against a named arm without worsening the other measure beyond 1.05. Report each workflow and pairwise comparison separately. Do not infer parity in hosts or commands that were not tested.

### Stage 4 — one measured expansion

Use `esuna discover`, local history, and host-visible measurements to rank uncovered families. For each family calculate `calls per 100 tasks × median avoidable host-visible bytes per call`. Calculate avoidable bytes as `max(0, native model-visible bytes − evidence-complete compact alternative bytes)`, including the first response, hints, and follow-ups on the same inputs under the same host limits. Do not credit bytes already hidden by the host. Mark comparisons with a failed or incomplete answer as ineligible and missing measurements as unknown. Rank eligible families by score and show evidence-miss rate and time to useful evidence alongside it.

- If an unsupported test or lint family dominates, add one structured formatter with raw fallback and exact-value checks.
- If the middle of long-running command output arrives too late, test bounded streaming on a single matched command and verify live stderr, backpressure, and exit status.
- If a recovery action costs extra turns on archived output, test one host’s native discoverable recovery route. Include schema and instruction overhead on tasks that never use it.
- If none of these clears the task-level gate, recommend the native command that already performs the task more efficiently and keep Esuna unchanged for that workload.

Roll back a filter or integration per command family if it loses required evidence, changes permissions, changes command status, exceeds output caps without a clear recovery path, or raises verified cost without a time or quality benefit. Keep a user-controlled bypass available and preserve raw archives under their current retention and redaction behavior. Avoid automatically loosening filters from recall counts alone. Current calibration is a heuristic based on retrieval events, not a task failure rate.

## Deferred work

- **Broad command-pack expansion** waits for discovery data showing which families matter after native host limits.
- **Generic AST-aware diffing** waits for tasks where declaration context is missing and raw patches are not enough. Preserve machine-readable diffs.
- **New MCP execution tools and provider proxies** wait for evidence that existing shell, query, and host interfaces cannot recover output safely. They add permissions, model turns, and cache or evidence risks.
- **More host integrations** wait until the four supported hosts have pinned-version install and result-replacement checks. Treat host-native capabilities as separate arms.
- **A release marketing claim about savings** waits for replicated provider measurements with a defined denominator, task success, full attempt accounting, and actual model-visible output. Keep fixture byte reduction labeled as a replay metric.

Evidence comes from the pinned repository state, linked competitive research, the supplied blueprint, and isolated local replay and synthetic command probes. No paid trials or competitor binaries were used. Effort and decision thresholds above are proposals. Provider cost and solve effects remain unmeasured for current Esuna.
