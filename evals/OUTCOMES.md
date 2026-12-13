# Offline task outcome evaluation

This evaluator checks whether a command's first displayed response contains the evidence needed to answer a task. It grades exact answers, counts failed attempts and retries in per-solve measures, and keeps workflows and cache states separate. It makes no model calls.

## Reproduce the local screen

Build the merged Esuna version and provide the pinned local Jest executable. The RTK and tokf flags are optional. The output directory must not already exist.

```sh
cargo build --release --locked
JEST_BIN=$(command -v jest)
python3 -B evals/outcome_local.py \
  --esuna target/release/esuna \
  --jest-bin "$JEST_BIN" \
  --blocks 5 --seed 20261212 --host-bytes 4096 \
  --out /tmp/esuna-outcome-4096
python3 -B evals/outcome_eval.py \
  /tmp/esuna-outcome-4096/plan.json \
  /tmp/esuna-outcome-4096/oracle.json \
  /tmp/esuna-outcome-4096/records.json \
  --output /tmp/esuna-outcome-4096/report.json
python3 -B -m unittest discover -s evals
```

Repeat with `--host-bytes 131072` and a new output path to compare display limits. The run needs Python 3.9 or newer, Cargo, Node/Jest, ripgrep, and any selected peers. To reproduce every peer arm, add `--rtk "$(command -v rtk)" --tokf "$(command -v tokf)"` with the pinned executables. The Esuna Jest arm enabled the opt-in `ESUNA_JEST_ASSERTIONS=1` setting. The generated `observations.json` records versions, binary hashes, byte counts, and output hashes. It does not store raw stdout or stderr. The recorded screen used Esuna 0.1.0 (SHA-256 `04ebac22f487d1138edf425774508a6a2eca7d1b2f65f3a1660f49216298ef1d`), Node 24.9.0, Jest package 30.2.0 (CLI 30.1.3), ripgrep 16.0.0, RTK 1.3.0, and tokf 0.2.55. The Jest executable hash covers its launcher only.

The runner writes fixture inputs, plan, oracle, and command records. `outcome_eval.py` scores those files and writes `report.json`. The scorer exits 0 when scoring completes, including an inconclusive result, 1 when required attempts are missing, and 2 when an input or integrity check fails.

## Local screening result

Each workflow used two distinct tasks and five randomized blocks. Every planned command attempt returned its expected exit status, 90 of 90 per display limit. These are scripted first-response fixtures, not agent runs.

| Workflow | Display limit | Native | Esuna | RTK | tokf | Scoped native `rg` |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Jest diagnosis | 4 KiB | 0/10 | 10/10 | 0/10 | 0/10 | — |
| Jest diagnosis | 128 KiB | 10/10 | 10/10 | 10/10 | 0/10 | — |
| Known-key search | 4 KiB | 0/10 | 0/10 | 0/10 | 0/10 | 10/10, 48–52 projected bytes |
| Known-key search | 128 KiB | 10/10 | 0/10 | 0/10 | 10/10 | 10/10, 48–52 projected bytes |

RTK produced two complete Jest assertion groups before projection at 4 KiB, with none surviving the simulated display limit. tokf omitted test titles and complete frames before projection in these Jest fixtures. Esuna Jest responses were 1,130–1,220 bytes. A scoped native command returned the known-key answer in 48–52 projected bytes. These results show display-size sensitivity for these fixtures. An exact-answer parser can also miss a different output format, so a zero score does not by itself prove the answer was absent. Every comparison was labeled `inconclusive` because the evidence was scripted. No model turns, verified agent solves, or provider costs were measured, and the results do not establish general superiority.

## Opt-in search run comparison

`--search-runs` adds an opt-in search arm against the same Esuna binary with its default behavior. It uses the same fixtures and oracle as the original screen.

| Workflow | Limit | Esuna default | Esuna opt-in | Native | RTK | tokf | Scoped native `rg` |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Known-key search | 4 KiB | 0/10 | 10/10 | 0/10 | 0/10 | 0/10 | 10/10, 48–52 B |
| Known-key search | 128 KiB | 0/10 | 10/10 | 10/10 | 0/10 | 10/10 | 10/10, 48–52 B |

Each row contains two distinct tasks, each repeated five times. All 100 planned commands per limit completed with the expected status. Opt-in output was 3,213–3,230 bytes versus 7,683–7,844 bytes by default. Median local time increased by about 1 ms. Comparisons remain inconclusive for agent performance. No model turns or provider costs were measured.

In six additional noisy-listing fixtures, exact target lines improved from 0/40 to 15/40 in the 4 KiB views. Diagnostic, Unicode, and sparse-file rows appeared. Irregular counters, opaque IDs, and a colon-bearing filename still missed. These exploratory cases informed development and are not independent confirmation.

## Irregular search and literal recovery

The optional `--search-sample` screen adds `ESUNA_SEARCH_RUNS=sample` beside mode `1`, default Esuna, native `rg`, RTK 1.3.0, and tokf 0.2.55. Each five-block run completed 250 scripted attempts with expected statuses. The three irregular-listing tasks scored 15/15 for sampled Esuna at both display limits. Mode `1`, default Esuna, RTK, tokf, and broad native search scored 0/15 at 4 KiB. At 128 KiB, native and tokf also scored 15/15. Scoped native search, where the key was supplied, scored 15/15 at both limits. Original known-key search and Esuna's Jest task results were unchanged.

At 4 KiB, sampled previews were 3,179–3,234 bytes. Regular/default previews were 8,482–9,122 bytes, and broad native output was 88,997–95,793 bytes. Median command time was 32 ms for sampling, 31 ms for mode `1`, 31 ms by default, and 21 ms for broad native search. These measure command runtime only.

A separate sealed, redaction-disabled probe covered four noisy listings across five repeats. Sampling surfaced 20/35 target lines on the first command, versus 0/35 with mode `1`. It retained 80/80 boundaries and 10/10 target lines in short lists. All 20 archives matched native output byte for byte. One additional `esuna recall <archive> --fixed-strings <known-literal>` lookup recovered each of the 15 missed lines. The earlier six exploratory listings improved from 15/40 with mode `1` to 35/40 with sampling. In a separate opaque-ID control, broad searches scored 0/5 at 4 KiB while scoped native search scored 5/5. At 128 KiB, broad native search and tokf also found the ID in all five attempts. Results are scripted and inconclusive for agent outcomes. No live models or provider costs were measured.

Reproduce the paired screen by adding `--search-sample` to the `outcome_local.py` command above, then pass the resulting plan, oracle, and records to `outcome_eval.py` as shown there. The original `--search-runs` screen remains reproducible with the same command and saved task set.

## Multi-file search

`--search-files BASELINE_ESUNA` runs the local search comparison without Jest or Node. It requires Esuna, the baseline binary, and ripgrep. RTK and tokf are optional. Each five-block run below completed 200 attempts using the merged PR #9 binary `92a7f7f` as baseline and candidate `a814425`, with seed `20261212`. Each broad arm receives the same public file list. Only the scoped control receives the known key. A scored row requires the displayed filename, line number, and complete record to match.

| Task | Limit | Sample | #9 sample | Mode 1 | Default | Native | RTK | tokf | Scoped `rg` |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Irregular files | 4 KiB | 15/15 | 5/15 | 5/15 | 5/15 | 5/15 | 5/15 | 5/15 | 15/15 |
| Irregular files | 128 KiB | 15/15 | 5/15 | 5/15 | 5/15 | 15/15 | 5/15 | 15/15 | 15/15 |

The predictable control scored 5/5 for PR #9 and candidate mode `1` at both limits. Candidate default, native, RTK, and tokf scored 0/5 at 4 KiB. In the opaque-ID control, all broad arms scored 0/5 at 4 KiB. At 128 KiB, native and tokf scored 5/5. Scoped `rg` scored 5/5 for both controls at both limits.

At 4 KiB, candidate output was 3,206–3,272 bytes, compared with 8,089–8,561 bytes for PR #9. Median command time was 45.3 ms for sampling, 42.5 ms for PR #9, 31.6 ms for broad native search, and 32.5 ms for scoped search. The sparse-file target appeared in every arm in this task set, so the first-view gain came from layout and per-file changes. Ripgrep file order can vary.

A separate probe was prepared before implementation. Across four large cases and five seeded file orders with single-threaded ripgrep, exact first-view rows increased from 20/70 to 55/70 at 4 KiB. Displayed file appearances increased from 75/95 to 90/95. All 20 candidate archives matched raw synthetic output byte for byte with redaction disabled. One literal lookup for each known missed ID recovered 15/15 targets, compared with 50 lookups for the prior sample. This measures scripted evidence visibility. It does not measure agent outcomes or provider cost.

Reproduce the paired comparisons from the repository root with the pinned PR #9 binary at `/path/to/esuna-92a7f7f`.

```sh
cargo build --release --locked
python3 -B evals/outcome_local.py \
  --esuna target/release/esuna \
  --search-files /path/to/esuna-92a7f7f \
  --rtk "$(command -v rtk)" --tokf "$(command -v tokf)" \
  --blocks 5 --seed 20261212 --host-bytes 4096 \
  --out /tmp/esuna-files-4096
python3 -B evals/outcome_eval.py \
  /tmp/esuna-files-4096/plan.json \
  /tmp/esuna-files-4096/oracle.json \
  /tmp/esuna-files-4096/records.json \
  --output /tmp/esuna-files-4096/report.json
```

Repeat with `--host-bytes 131072` and a new output directory. The target fixtures and task oracle are synthetic.

## Focused literal search

`--search-focus BASELINE_ESUNA` runs four tasks across eight arms and five randomized blocks, for 160 completed attempts per display limit. It requires the candidate, baseline, `rg`, and `grep`. RTK and tokf are optional. The pinned baseline is the merged PR #10 commit `938f151`, and the runtime candidate is `4e667c0`. The feature uses `esuna --focus LITERAL -- rg -n ...` with the caller's known literal and original broad command. The scoped native and `--then 'grep -F -e LITERAL'` controls receive the same key. Other broad arms do not. A correct answer includes all and only matching rows containing both the original search term and the literal, with the exact filename, line, and full record.

| Display limit | Focus | `--then` | Key-only `rg` | PR #10 sample, candidate sample, RTK | Broad native `rg`, tokf |
| --- | ---: | ---: | ---: | ---: | ---: |
| 4 KiB | 20/20 | 20/20 | 15/20 | 0/20 each | 0/20 each |
| 128 KiB | 20/20 | 20/20 | 15/20 | 0/20 each | 20/20 each |

At both limits, focus showed 43–57 additional broad-search rows and a broad archive receipt in 20/20 attempts. It used 3,187–3,269 output bytes. `--then` emitted 57–99 bytes containing only the matching records and had no broad archive receipt. Key-only `rg` also omitted the broad context and returned an out-of-scope duplicate in five of the 20 attempts.

A separately prepared probe covered six cases with five seeded file orders at 4 KiB. Focus surfaced 30/30 targets in one command each, including all 15 opaque IDs. PR #10's sample surfaced 10/30 in its first response and needed 20 more literal archive lookups to recover all 30. Both preserved the full search output byte for byte in 30/30 archives when synthetic-data redaction was disabled for verification. Key-only `rg` and `--then` each surfaced 30/30 in one command, though neither retained a broad archive. Median local command time per task in this independent probe was 34.0 ms for focus, 33.1 ms for `--then`, 23.6 ms for key-only `rg`, and 37.6 ms for PR #10's sample plus archive recovery. Results are scripted. They do not measure model outcomes or provider cost.

Reproduce the paired comparison from the repository root with `rg` and `grep` installed. Build Esuna from this checkout and supply the merged PR #10 binary at `/path/to/esuna-938f151` as baseline. Run the same command again with a new output directory and `--host-bytes 131072`.

```sh
cargo build --release --locked
python3 -B evals/outcome_local.py \
  --esuna target/release/esuna \
  --search-focus /path/to/esuna-938f151 \
  --blocks 5 --seed 20261212 --host-bytes 4096 \
  --out /tmp/esuna-focused-4096
python3 -B evals/outcome_eval.py \
  /tmp/esuna-focused-4096/plan.json \
  /tmp/esuna-focused-4096/oracle.json \
  /tmp/esuna-focused-4096/records.json \
  --output /tmp/esuna-focused-4096/report.json
```

Repeat with `--host-bytes 131072` and a new output directory. The task fixtures are synthetic. No model calls or provider usage were recorded.

## Multi-target search

`--search-batch BASELINE_ESUNA` compares the new repeated `--focus` option with one `--focus` call per distinct literal, the existing `--then` grep shaper, native search, RTK 1.3.0, tokf 0.2.55, the same candidate using the sample preview, and scoped native search. Each limit uses four synthetic tasks and five randomized blocks across eight arms. Runtime commit `74ac226` was compared with the merged PR #11 baseline `711b1d8`. The batched, repeated-focus, newline-pattern grep, and key-only `rg` arms receive the known keys. Other arms receive the same original broad command and paths without those keys. A correct answer contains all and only the rows containing both `handoff` and at least one supplied literal, with the exact path, line number, and text.

| Display limit | Batched focus | Repeated single-literal focus | `--then` grep | Candidate sample | Key-only `rg` | RTK | Broad native `rg`, tokf |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 KiB | 20/20 | 20/20 | 20/20 | 5/20 | 15/20 | 0/20 | 0/20 each |
| 128 KiB | 20/20 | 20/20 | 20/20 | 5/20 | 15/20 | 0/20 | 20/20 each |

Each limit contained 160 planned attempts and 190 shell commands, all with expected status. The 20/20 repeated-focus result is the union after one search per distinct literal, with the display cap applying separately to each command. The four tasks had 3, 2, 3, and 2 distinct literals. Repeated single-key focus across five blocks took 50 commands. Batched focus and `--then` grep used 20 commands. At 4 KiB, combined displayed bytes for batched focus were 64,393 versus 164,892 across repeated displays. Batched previews retained 44–46 additional broad-search rows and an archive receipt in every attempt. The `--then` control used one quoted newline-separated `-e` pattern list and showed only target rows in 101–183 bytes per task, with no broad context or archive receipt. Key-only `rg` returned an out-of-scope row in five attempts. RTK, broad native `rg`, and tokf missed the targets at 4 KiB. The broad native and tokf arms each found all targets at 128 KiB.

A separately frozen probe covered four other cases with five seeded file orders at 4 KiB, each with three distinct literals. Batching returned all 50 target rows in 20/20 attempts, compared with 60 searches for repeated single-literal focus. Combined projected bytes fell from 199,062 to 64,652, a 67.5% reduction. Each archive matched the broad child output byte for byte with redaction disabled. A native `rg | grep` pipeline also returned the exact rows in 20 searches with smaller output, but it did not retain broad context or an archive receipt. These local scripted comparisons do not measure agent outcomes, provider cost, or general superiority.

Reproduce the matched screen from the repository root with `rg` and `grep` installed. Build the merged PR #11 binary as the baseline. RTK and tokf are optional. Run the command again with `--host-bytes 131072` and another output directory.

```sh
cargo build --release --locked
python3 -B evals/outcome_local.py \
  --esuna target/release/esuna \
  --search-batch /path/to/esuna-pr-11 \
  --rtk "$(command -v rtk)" --tokf "$(command -v tokf)" \
  --blocks 5 --seed 20261212 --host-bytes 4096 \
  --out /tmp/esuna-batch-4096
python3 -B evals/outcome_eval.py \
  /tmp/esuna-batch-4096/plan.json \
  /tmp/esuna-batch-4096/oracle.json \
  /tmp/esuna-batch-4096/records.json \
  --output /tmp/esuna-batch-4096/report.json
```

The local screen used no model calls or provider usage.

## Multi-target archive lookup

`esuna recall REF --fixed-strings KEY ...` scans one stored archive for the union of caller-supplied literals. Runtime commit `d030034` was compared with merged PR #12 (`2651a40`) across seven synthetic archive shapes and five seeded layouts per shape. Each arm used the same frozen plain or gzip archive. The 4,000-byte display cap includes stderr omission hints.

| Approach | Calls | Present key instances recovered | Exact complete visible results |
| --- | ---: | ---: | ---: |
| Batched fixed strings | 35 | 85/85 | 25/35 |
| Repeated fixed strings | 105 | 85/85 | 25/35 |
| One regex lookup | 35 | 75/85 | 25/35 |
| Native `rg -z -F` | 35 | 75/85 | 25/35 |

The key total spans 30 trials with at least one present key. Five all-absent trials are excluded from key coverage and counted among the exact results. In the crowded-middle case, batching and repeated lookups recovered all three keys in all five trials. The one-pass regex and ripgrep commands produced all matching rows before projection, but their simulated host displays showed only the early common key because two rare matches fell outside the head/tail view. The 4,000-byte limit applies separately to each command. Ten of the 35 trials still omitted matching rows under that limit. Batched lookup returns exit 3 in those cases and preserves the first affordable representative for each new key. A later hit for a new literal can replace extra hits for a literal already shown.

Batched lookup returned 425 whole matching rows across the screen. Repeated lookups returned 445 because each literal had a separate 4,000-byte budget. Both methods covered the same 85 present literal instances.

At a 256-byte cap, batching recovered 83/85 present key instances, compared with 85/85 for repeated lookups and 70/85 for each one-pass control. At 128 KiB, all approaches returned exact complete results in 35/35 trials. Runtime medians are local subprocess measurements and do not represent model or provider speed.

Reproduce the comparison from the repository root. Build Esuna and provide the merged PR #12 binary as the baseline. `rg` and `gzip` must be available on `PATH`.

```sh
cargo build --release --locked
python3 -B evals/recall_bench.py \
  --baseline /path/to/esuna-2651a40 \
  --candidate target/release/esuna \
  --trials 5 --host-bytes 4000 > /tmp/recall-report.json
```

The local reports measure command output and simulated host display only. This screening used no live model calls and recorded no provider costs.

## Paginated archive recovery

Runtime `7722468` and PR #13 baseline `17d0922` ran on seven synthetic archives with five seeded layouts each. The 35 cases included five with no matches and 1,675 matched physical rows totaling 178,864 bytes. The comparison used a 4,000-byte per-command cap. Complete means exact ordered bytes.

| Method | Complete trials | Matched rows | Commands |
| --- | ---: | ---: | ---: |
| PR #13 batched fixed strings | 25/35 | 425 | 35 |
| Escaped `--grep`, head/tail projection | 25/35 | 415 | 35 |
| `--grep` with `sed -n` windows | 35/35 | 1,675 | 75 |
| Paginated literal recall | 35/35 | 1,675 | 70 |

The window control selected 36 lines per command from the declared 109-byte maximum fixture row width. This bound is `floor(4,000 / 109)`. It used 150 tool processes, excluding the shell launcher. Pagination added 1,330 cursor bytes. At a 256-byte cap, paging completed exactly in 836 calls. Two-row grep windows completed exactly in 860 calls. At 131,072 bytes, each method completed exactly in 35 calls.

These local synthetic comparisons used Bash and `sed` for the window control. No live models were called and no provider costs were recorded. Reproduce with Esuna built as the candidate and PR #13 binary as baseline. `bash` and `sed` must be on `PATH`.

```sh
cargo build --release --locked
python3 -B evals/recall_pages.py \
  --baseline /path/to/esuna-17d0922 \
  --candidate target/release/esuna \
  --host-bytes 4000 --trials 5
```

The command writes a JSON report to stdout.

## Persistent page session

Runtime `da6312c` adds an opt-in in-memory session for callers that can keep one Esuna process open while requesting bounded pages. The local probe used seven shuffled trials per arm on macOS arm64. The large synthetic log contains 30,000 lines and 5,681,632 decoded bytes. Its 275 matching rows total 50,308 bytes, so they span 13 responses at the 4,000-byte per-page cap. A separate 18,204-byte log with eight matches checks small-input behavior. The comparison includes gzip and plain archives with history disabled and enabled.

| Archive and history | PR #14 independent | Current independent | Session | One 131,072-byte call |
| --- | ---: | ---: | ---: | ---: |
| Large gzip, off | 255.3 ms | 255.6 ms | **23.1 ms** | 13.5 ms |
| Large gzip, on | 273.4 ms | 272.1 ms | **32.1 ms** | 16.1 ms |
| Large plain, off | 174.0 ms | 173.5 ms | **16.7 ms** | 7.2 ms |
| Large plain, on | 189.5 ms | 189.3 ms | **25.5 ms** | 9.6 ms |

Values are median full-workflow times across seven trials. The session used one process and 12 newline requests for the 13 responses. Independent paging started 13 processes. The script requested each next page immediately. The PR #14 and current independent arms reproduced the same ordered output, cursor bytes, response sizes, and exit states. The session and independent arms emitted the same ordered rows. Each session cursor matched the same position and content as independent paging. Final statuses were observed from the process exit. The 131,072-byte call returned the same complete rows once without a cursor. The history-enabled probe started a fresh database for each workflow and checked delivered page records. On the 18 KB control, session and independent-page times were similar at about 2.4 to 2.7 ms without history and 4.9 to 5.0 ms with history.

The 131,072-byte call recovered the same output faster than opening a session. Session mode is useful when a host needs the 4,000-byte page limit across many responses. Measurements cover local process and archive work on one macOS arm64 host. They do not measure remote hosts or model time. No live model calls or provider costs were included.

Reproduce from the repository root after building the runtime and supplying a PR #14 binary.

```sh
cargo build --release --locked
python3 -B evals/recall_session.py \
  --baseline /path/to/esuna-abe9329 \
  --candidate target/release/esuna \
  --trials 7
python3 -B evals/recall_session.py \
  --baseline /path/to/esuna-abe9329 \
  --candidate target/release/esuna \
  --trials 7 --history
```

Each command writes one JSON report to stdout. The test suite verifies stream handling, cursor recovery, and exact comparison across the session and independent-page workflows.

## Importing a real host run

The scorer consumes `plan.json`, `oracle.json`, and `records.json`. The synthetic `dataset(evidence="host")` in `test_outcome_eval.py` demonstrates the schema but is not host evidence. A real plan uses `schema`, `evidence: "host"`, `candidate`, `seed`, `arms`, `runtime` (`host`, `model`, `effort`, `display_limit`), `caches`, `blocks`, `max_retries`, and `tasks`. Each task has `id`, `workflow`, `kind`, and compared `arms`, plus a distinct `fixture_sha256`. `confirmatory` pins `min_tasks`, `min_blocks`, `oracle_sha256`, and `spend_cap_usd_micros`. The minimum design uses 20 distinct tasks and five blocks, but meeting those counts alone does not guarantee a pass. Keep workflows and cache strata separate. The oracle's `answers` maps task IDs to exact answer keys. Jest keys contain `suite`, `test`, `expected`, `received`, and `location`. Search keys contain `path`, `line`, and `text`.

The records file binds `plan_sha256` and `oracle_sha256` to the exact input bytes and contains a `records` array. Each slot names `task`, `cache`, `block`, `arm`, and `order`. Derive `order` from `arm_order(plan, task, cache, block)`. Its `attempts` array records `status`, `answer`, `elapsed_ms`, `tool_calls`, `model_turns`, and `cost_usd_micros` in microdollars. Host attempts also include a distinct `source_sha256` and `usage` with `uncached_input`, `cache_read`, `cache_write`, and `output`. A real host run supplies `protected_checks` with `passed` and a digest for the independently verified checks. Include failed, timed-out, aborted, and retried attempts.

The evaluator hashes the exact plan and oracle bytes and checks that records bind to them. Fixture and attempt source digests must be distinct. These checks bind the submitted files together, but do not prove that they came from a real host run. Independently verify the task selection, original host artifacts, model-visible output, accounting, protected checks, and hashes before treating imported results as evidence.

Unknown cost or usage remains unknown. Per-solve cost and elapsed time sum all attempts, including failures and retries, then divide by verified solves. A metric is undefined when no task is solved. The spend cap is reported from imported telemetry. It does not enforce spending during a run.

For eligible host evidence, the lower 95% bound for verified-success difference must exceed -5 percentage points. Repeated blocks stay grouped by task in exploratory bootstrap intervals, and the quality bound also uses a conservative adverse-task bound.

Against a named comparator, `advantage_in_sample` requires the upper 95% cost-per-solve ratio to be at most 0.95 or the upper 95% time-per-solve ratio at most 0.90, with the other ratio at most 1.05. `parity_in_sample` requires upper 95% cost and time ratios at or below 1.05. Both labels require the quality condition above, complete protected checks and telemetry, adequate task and block counts, and spend within the declared cap. These minimum counts alone do not guarantee a pass. Both labels are in-sample results and need independent replication before any broad claim.

This guide summarizes `outcome_local.py`, `outcome_eval.py`, their tests, and the local reports generated 2026-12-12 and 2026-12-13.
