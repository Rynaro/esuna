# Esuna delivery roadmap

**Updated** 2026-12-13 · **Research and evidence** [Competitive landscape](research/2026-12-12-competitive-landscape.md) · [Local comparison report](../evals/LOCAL_BENCHMARK.md) · [Outcome evaluation](../evals/OUTCOMES.md)

## Direction

Prioritize reliable first results, exact recovery, and unchanged command behavior. Choose the next work from measured task demand and host-visible results. The existing [CLI reference](REFERENCE.md), [filter guide](FILTERS.md), [hook guide](HOOKS.md), and [evaluation guide](../evals/README.md) describe capabilities already in the repository.

The initial research found two Stage 1 defects. Wrapped `cat` could change unsafe bytes, and a capped indexed query could omit its matching line. Stage 1 fixed both. Unsafe output passes through unchanged, and bounded query output keeps a whole matching line or reports that it did not fit. For a stable source file and known key, native scoped search can be the shortest path. A 3,000-line synthetic example returned a 117-byte record with scoped `rg`; `esuna recall --grep` also retrieved the exact line from its archive.

## Delivery status

| Stage | Status | Result |
|---|---|---|
| 1. Byte fidelity and bounded recovery | Complete | Unsafe bytes and disabled direct execution pass through. Capped queries retain complete matching lines or return an omission status and recovery hint. |
| 2. First-view test evidence | Complete, opt-in | A recognized default Jest reporter can retain complete assertion groups with test titles and source frames. Ambiguous or unsupported formats use the existing output path. |
| 3. Matched local task comparisons | Screening complete | Five randomized blocks across nine workflows, with pinned Esuna and peer binaries. Provider usage and actual model outcomes were unavailable, so confirmatory provider comparisons remain deferred. |
| 4. Measured expansion | Local screening complete, opt-in | Live stderr for direct built-in Cargo tests passed local latency and output gates. It remains opt-in while broader workflow and host coverage are gathered. |
| 5. Numbered search preview | Local screening complete, opt-in | Matched fixtures scored 10/10 with predictable runs and 0/10 with Esuna's default preview at both simulated display limits. See the [search comparison](../evals/OUTCOMES.md#opt-in-search-run-comparison). |
| 6. Irregular listings and literal recovery | Local screening complete, opt-in | Sampling surfaced rare changes in irregular numbered listings. A bounded literal archive lookup recovers known keys that cannot be identified from the first listing. See the [search comparison](../evals/OUTCOMES.md#irregular-search-and-literal-recovery). |
| 7. Multi-file search sampling | Local screening complete, opt-in | Per-file sampling raised exact answers from 20/70 to 55/70 across the independent multi-file probe. See the [multi-file comparison](../evals/OUTCOMES.md#multi-file-search). |
| 8. Focused literal search | Local screening complete, opt-in | A caller-supplied literal can surface opaque identifiers while preserving broad search context and archive recovery. See the [focused search comparison](../evals/OUTCOMES.md#focused-literal-search). |
| 9. Multi-target search | Local screening complete, opt-in | Repeated `--focus` flags retrieve several caller-supplied literals in one broad search. See the [multi-target comparison](../evals/OUTCOMES.md#multi-target-search). |
| 10. Multi-target archive lookup | Local screening complete | Repeated `recall --fixed-strings` flags recover several known literals from one stored archive. See the [archive lookup comparison](../evals/OUTCOMES.md#multi-target-archive-lookup). |
| 11. Paginated archive recovery | Complete | Ordered, bounded literal pages recover complete matching rows with stale-cursor checks. |
| 12. Persistent page sessions | Complete | One validated archive snapshot serves a sequence of bounded recovery pages. |
| 13. 0.15.0 expansion | Candidate complete, release pending | Structured records, normalized diagnostics, configuration-only doctor readiness, safer hook preflight, and four verified package targets. Local evidence and contract boundaries are in the [compatibility guide](COMPATIBILITY.md) and [evaluation guide](../evals/README.md#structured-output-comparisons). No tag or release exists. |

## Stage 1 — byte fidelity and recovery

Tests cover stdout and stderr independently, invalid UTF-8, NUL, direct bypass, Unix signal status, and a `--then` shaper receiving the original bytes. When either captured stream contains invalid UTF-8 or NUL, Esuna passes both through and skips history and archive storage. `ESUNA_DISABLED=1` or `true` bypasses direct command filtering and storage. A configured `--then` shaper still runs under the selected status policy.

The query byte cap includes the complete rendered response. When a match needs a shorter preview, complete matching lines take priority over optional context and secondary hits. If no full hit fits, query exits 1 with empty stdout and a bounded recovery hint when space allows. See [CLI reference](REFERENCE.md#output-recall-and-privacy).

## Stage 2 — first-view assertion evidence

The shipped Jest filter retained test names and frames while dropping expected/received values in a local failure fixture. Offline scoring now checks that the test, values, and location remain associated in the first view or in a specifically scored archive recovery. The opt-in `ESUNA_JEST_ASSERTIONS=1` path recognizes the default Jest failure reporter, keeps complete assertion bodies, titles, and matching frames, and caps a preview only when it fits. Unrecognized structures use the established filter path. A recognized, complete assertion whose preview exceeds the budget is shown in full. Real Jest and held-out fixtures exercise separate suites, root and space-containing test paths, nested diffs, multiline values, and repeated field names. These regressions were also verified with real Jest output. See [CLI reference](REFERENCE.md#optional-jest-assertion-preview) and [local comparisons](../evals/LOCAL_BENCHMARK.md).

This formatter is deliberately scoped to the built-in Jest filter and its default reporter. Other reporters, JSON mode, command pipelines, custom filters, or incomplete structures stay on the established path.

## Stage 3 — matched local task comparisons

The local runner exercises terse success, real and generated Jest failures, known and ephemeral searches, a large read, repeat and edit behavior, and slow success and failure commands. Five randomized blocks use reset workspaces and a simulated 4,096-byte host display cap. Expected values remain hidden from recovery selectors. Pinned peers are included only where their command interface overlaps.

Across five real Jest runs, the opt-in preview retained both assertion values and locations in the first response every time. Stage 1 and RTK recovered the evidence after one extra command on all five runs. For a known search key, a scoped native `rg` command returned the exact record in a median of 47 projected bytes. That is an efficiency reference for a term already known to the caller.

These are command and simulated-display results. They do not model a language model, provider accounting, or a production host. The first-view and recovery counts describe only the listed fixtures. Full per-workflow results and the exact runner are in [local comparisons](../evals/LOCAL_BENCHMARK.md).

## Stage 4 — bounded live Cargo diagnostics

A five-block screen using Cargo-shaped fixtures compared native Cargo with same-binary buffered, opt-in streaming, and bypass modes. For failing and passing test commands, streaming brought the selected diagnostic to the subprocess pipe roughly 300 ms earlier than buffered Esuna. The same-task output remained compact at 389 bytes on failure and 376 bytes on success, compared with 3,013 and 3,002 bytes from bypass. Each mode preserved its expected exit status and exact diagnostic.

A separate warm Cargo/libtest probe verified the behavior on real offline Rust tests, including a controlled 350 ms delay. Across five matched blocks, first stderr evidence arrived in a median of 412.47 ms with same-binary buffered Esuna and 42.19 ms with the live option on failure. Success medians were 430.69 ms and 28.37 ms. Each mode returned the expected status and emitted the exact diagnostic once. Overall elapsed time remained within the predeclared 1.05 ratio. These timings describe local pipe arrival, not when a host displays the diagnostic to a model.

Set `ESUNA_CARGO_LIVE_STDERR=1` for direct built-in `cargo test` runs. Stderr streams live and is not included in recall archives. Safe stdout can still be compacted while at or below 1 MiB. Unsafe output and stdout overflow pass through and skip storage. Disable the variable to return to buffered behavior. See [CLI reference](REFERENCE.md#optional-live-cargo-stderr).

## Stage 5 — numbered search preview

The opt-in `ESUNA_SEARCH_RUNS=1` preview folds long runs of numbered `rg` or `grep` matches when paths, literal text, and numeric steps remain consistent. It retains full run boundaries, exceptional rows, and diagnostics. Omitted rows stay available through the raw recall archive. Unsupported formats and ambiguous file boundaries use the established search path. See [CLI reference](REFERENCE.md#optional-numbered-search-preview) and the [local matched screen](../evals/OUTCOMES.md#opt-in-search-run-comparison).

## Stage 6 — irregular listings and literal recovery

The original sampler handled irregular results in one file. `esuna recall <path> --fixed-strings <literal>` scans an archive for a known key within a byte limit, even without an overflow index. Local scripted comparisons improved first-view recovery for the tested noisy listings. Fields that vary on most rows and opaque values without a visible signal can still be missed. These screens do not measure model outcomes. See [CLI reference](REFERENCE.md#optional-numbered-search-preview) and [irregular search results](../evals/OUTCOMES.md#irregular-search-and-literal-recovery).

## Stage 7 — multi-file search sampling

The `sample` fallback preserves evidence from supported numbered listings across multiple files. It analyzes contiguous file groups with separate row shapes and one shared display budget. Short files, file endpoints, diagnostics, and exceptional rows remain visible when the complete required set fits. Ambiguous or repeated file groups, and repeated or decreasing line numbers within a file, use the established output path. The feature remains opt-in. The scripted comparison increased exact first-view rows from 20/70 to 55/70 in an independent probe. See [local multi-file results](../evals/OUTCOMES.md#multi-file-search).

## Stage 8 — focused literal search

`esuna --focus <literal> -- rg -n ...` prioritizes every matching numbered payload row while keeping the original search scope. The same option supports `grep`. File endpoints and protected diagnostics remain visible within the shared preview budget. A broad archive pointer preserves the full result. Use `rg -F` or `--then 'grep -F ...'` when only the keyed rows are needed. Unsupported or ambiguous output falls back to the established preview. See [focused search results](../evals/OUTCOMES.md#focused-literal-search).

## Stage 9 — multi-target search

Repeated `--focus` flags let callers supply several known literals while Esuna runs one original numbered search. A row is selected when its payload contains any literal. Overlapping matches display once, and the archive retains the original broad result. In four synthetic tasks at both display limits, the batched and repeated single-literal variants each returned the exact rows in 20/20 attempts. Batching used 20 commands per limit, while repeated single-literal calls used 50. The independent three-literal probe also cut searches from 60 to 20 across 20 cases. These scripted checks do not measure model outcomes or provider cost. See [multi-target results](../evals/OUTCOMES.md#multi-target-search).

## Stage 10 — multi-target archive lookup

Repeated `--fixed-strings` flags select a union of known literals from one stored archive under one shared output cap. For crowded results, lookup gives each new literal a first whole matching line when it fits alongside earlier representatives. A later hit for a new literal can replace extra hits for a literal already shown. Selection is best-effort and preserves archive order. The 4,000-byte local screen recovered 85/85 present literal instances in 35 batched calls, compared with the same coverage in 105 repeated lookups. A one-pass regex or `rg` display showed 75/85 because rare keys in the middle fell outside the simulated head/tail view. These scripted results do not measure provider outcomes or cost. See [archive lookup results](../evals/OUTCOMES.md#multi-target-archive-lookup).

## Stage 11 — paginated archive recovery

Opt-in `--page` starts an ordered literal lookup that returns complete matching physical rows with a continuation cursor. Repeat the same archive and literal set with `--cursor TOKEN` to continue. Each page rereads and validates the archive, and stale content or literals are rejected. If a page cannot fit its next row and cursor, Esuna gives a larger `--max-bytes N` retry hint when space permits. Local synthetic comparisons recovered all rows in 35/35 cases at a 4,000-byte cap in 70 calls. At 256 bytes, paging used 836 calls and remained exact. These local screens do not measure model outcomes or provider cost. See [paginated archive recovery](../evals/OUTCOMES.md#paginated-archive-recovery) and [CLI reference](REFERENCE.md#ordered-literal-recall-pages).

## Stage 12 — persistent page sessions

Opt-in `--page-session` loads, validates, and searches one archive snapshot while a caller requests one bounded page at a time. Each newline on stdin advances one page, and the ordinary cursor remains available if the session ends early. On a 5.68 MB synthetic gzip log with 275 sparse matches and 13 pages, median local recovery time fell from 273 ms to 32 ms with history enabled. A single 131,072-byte response took 16 ms. The 18 KB control showed little session benefit. The script requested each next page immediately. See [persistent page-session results](../evals/OUTCOMES.md#persistent-page-session) and [CLI reference](REFERENCE.md#persistent-page-session).

## Stage 13 — 0.15.0 expansion

Esuna 0.15.0 adds explicit `records` and `diagnostics` commands with versioned JSON responses, bounded whole-row pagination, and archive input. `doctor --json --check` reports host configuration readiness without launching a host. `init` plans and validates selected targets before per-file writes, refuses symlink targets, and protects custom OpenCode plugins. The package workflow checks extracted binaries for Linux x86_64 and aarch64 and macOS x86_64 and aarch64.

Local checks compared 25 synthetic recovery cases and four real reports from Cargo, Ruff, and ESLint. These are format and fixture screens. They do not measure agent success, provider usage, cost, or broad competitor performance. At a 256-byte cap, scoped Python search performed better than Esuna, so these results do not support a universal preference. Details and reproduction are in the [structured output comparison](../evals/README.md#structured-output-comparisons).

### Hardening roadmap

The [0.15 to 1.0 readiness tracker](https://github.com/Rynaro/esuna/issues/17) organizes the reproduced hardening work. Each issue defines EARS acceptance criteria with stable IDs and a verification method.

Focused contributor workflows for filter development, shell parity, hook setup, evidence recovery, and local evaluation are indexed in the [Esuna contributor skills guide](../skills/README.md). Use the roadmap issue template and EARS linter to preserve stable acceptance IDs and verifiable criteria.

| Priority | Issue | Focus |
|---|---|---|
| P0 | [#18](https://github.com/Rynaro/esuna/issues/18) | Preserve early output and termination in rewritten pipelines |
| P0 | [#19](https://github.com/Rynaro/esuna/issues/19) | Preserve unrelated settings during hook setup and removal |
| P1 | [#20](https://github.com/Rynaro/esuna/issues/20) | Read every gzip member through all recall modes |
| P1 | [#21](https://github.com/Rynaro/esuna/issues/21) | Reject duplicate decoded JSON keys consistently |
| P1 | [#22](https://github.com/Rynaro/esuna/issues/22) | Detect disabled Claude hooks in doctor |
| P1 | [#23](https://github.com/Rynaro/esuna/issues/23) | Compare automatic rewriting with native shell behavior |
| P2 | [#24](https://github.com/Rynaro/esuna/issues/24) | Measure memory and latency on large and long streams |
| P2 | [#25](https://github.com/Rynaro/esuna/issues/25) | Broaden compatibility and peer comparisons |

Start #18 and #19 in parallel. Develop the #23 fixtures with #18, then use both for #24. Include #20 and #21 in the #25 compatibility runs. Keep the release assessment on hold until P0 and P1 acceptance evidence is complete. No paid model trials are required.

## Next checks and rollback

- Measure supported hosts’ actual visible output and concurrent draining of stdout and stderr.
- Expand local workflows only where discovery or task evidence shows demand.
- Start provider-controlled comparisons only after defining the tasks, cache policy, sample size, and spend cap. Until then provider cost and solve effects remain unknown.
- Use the offline outcome evaluator to validate answer grading and host record ingestion before any provider trial. Its scripted fixtures are screening evidence only.
- Unset `ESUNA_CARGO_LIVE_STDERR`, `ESUNA_JEST_ASSERTIONS`, or `ESUNA_SEARCH_RUNS` to return the affected command to the established behavior.

Keep the native scoped command available where it answers a known-key search more directly. Defer broader formatters, host recovery integrations, and savings claims until matched, evidence-complete measurements support them.

## Future provider comparison gate

The local screens select candidates for further testing; they do not establish model quality, provider savings, or broad parity. Before any provider trial, pin the task set, model, effort, cache strata, sample policy, accounting rules, and spend cap.

For the pilot selection signal, seek either a 15 percentage-point increase in complete first-view answers or one fewer unnecessary recovery call per eligible task, while retaining required evidence. Five blocks show early variation and do not support a broad claim. If usage is missing, cost stays unknown.

A confirmatory candidate must pass protected semantic and byte checks. The lower 95% confidence bound for the verified-success difference must exceed -5 percentage points. In addition, either the upper 95% bound for cost per verified solve must be at most 0.95, or the elapsed-time-per-solve ratio must be at most 0.90. Keep the other metric within 1.05. Compute each per-solve metric by summing cost or elapsed time across every attempt, including failures and retries, then dividing by verified solves. The metric is undefined when there are zero verified solves. Bootstrap matched task clusters so repeated blocks of the same task remain together.

For a named workflow, parity requires the same quality conditions and cost and time per verified solve within 1.05 of each named native or peer arm. An Esuna advantage clears the 0.95 cost ratio or 0.90 time ratio without worsening the other metric beyond 1.05. Publish each tested workflow and comparison separately. These are proposed thresholds, not current results.

For a future Stage 4 family screen, rank eligible work as `calls per 100 tasks × median avoidable host-visible bytes per call`. Avoidable bytes are the positive difference between native model-visible bytes and an evidence-complete compact alternative, including recovery calls under the same host limit. Exclude bytes already hidden by the host. Report evidence misses and time to useful evidence beside the score. A candidate that fails or has incomplete evidence is ineligible.

Roll back a filter or integration for a command family if it loses required evidence, changes command status or permissions, exceeds its output bound without clear recovery, or increases verified cost without a time or quality gain. Keep a user-controlled bypass.

## Deferred work

- Broader command packs wait for discovery showing demand after native host limits.
- AST-aware diff formatting waits for tasks where declaration context is missing from ordinary diffs.
- New MCP execution tools and provider proxies wait for evidence that shell, query, and host interfaces cannot recover output safely.
- Additional host integrations wait for pinned install and result-replacement checks across the four supported hosts.
- Savings claims wait for replicated provider measurements with verified tasks, full attempt accounting, and actual model-visible output.

## Provenance

This roadmap summarizes the source research, commits 6cb5c4f, 04b587f, 087e74c, 74ac226, and d030034, the local task screens, and warm local Cargo tests. See the [benchmark report](../evals/LOCAL_BENCHMARK.md) and [outcome evaluations](../evals/OUTCOMES.md) for pinned measurements and reproduction steps. The reported pilots ran on the listed commits. The Jest regressions found during review were fixed and rechecked on real output. No provider usage was collected.
