# Local comparison results

**Run date** 2026-12-12 · **Environment** macOS arm64, Rust/Cargo 1.95.0, Python 3.14.6, ripgrep 16.0.0 · **Provider use** None

This report covers local command execution and output visibility checks. It contains no model verdicts, provider usage, billing, or production-host measurements.

## Method

The task runner uses five randomized matched blocks. Each arm starts in a fresh workspace with the same input. The simulated host returns a 4,096-byte head/tail projection. Evidence checks require exact answer lines and, for Jest, association with the right test title and source frame. Recovery gets one scoped command selected from public output, except for deliberately repeated calls where a verified same-session result may be reused. Ephemeral search input is removed after the first command, so recovery can only use displayed archive evidence. Expected answer values are not included in search selectors.

Stage 3 ran 180 arm attempts and 300 command calls, including recovery. Stage 4 added same-binary buffered, live-stderr, and disabled arms for the slow success and failure tasks, for 200 arm attempts and 320 command calls. The post-review candidate was also rerun through the same task screen. It preserved the complete-evidence and status counts shown here.

### Pinned tools

| Tool | Version |
|---|---|
| Esuna baseline | Commit `95d349bea834b5c26853bfad070db6502505face` |
| Jest | Package 30.2.0, installed CLI reported 30.1.3 |
| RTK | RTK OSS 1.3.0 |
| tokf | CLI 0.2.55 |
| sqz, separate search check | 2.2.0 |
| ripgrep | 16.0.0 |

RTK and tokf were included only for workflows with a supported command interface. Native scoped search is listed as an efficiency ceiling when the query key is known in advance. sqz was a separate stdin postprocessor check, not a proxy arm in the matched task runner.

## Stage 3 task results

Entries are complete first responses, and then completed answers after at most one eligible recovery, out of five blocks. Projected bytes are median output bytes under the simulated display cap, including recovery output when used. All tested arms returned the expected command exit status in all five blocks.

| Workflow and arm | First / 5 | After recovery / 5 | Median projected bytes | Calls / 5 |
|---|---:|---:|---:|---:|
| Generated Jest fixture, native | 0 | 0 | 4,056 | 5 |
| Generated Jest fixture, Stage 1 | 0 | 5 | 1,976 | 10 |
| Generated Jest fixture, Stage 2 | 5 | 5 | 1,178 | 5 |
| Generated Jest fixture, RTK OSS | 0 | 5 | 2,580 | 10 |
| Generated Jest fixture, tokf | 0 | 0 | 5,625 | 10 |
| Real Jest, native | 0 | 0 | 2,460 | 5 |
| Real Jest, Stage 1 | 0 | 5 | 1,748 | 10 |
| Real Jest, Stage 2 | 5 | 5 | 1,229 | 5 |
| Real Jest, RTK OSS | 0 | 5 | 4,443 | 10 |
| Real Jest, tokf | 0 | 0 | 5,286 | 10 |
| Known-key search, native broad command | 0 | 5 | 4,079 | 10 |
| Known-key search, Stage 1 / Stage 2 | 0 | 5 | 4,082 | 10 |
| Known-key search, RTK OSS | 0 | 5 | 2,321 | 10 |
| Known-key search, tokf | 0 | 5 | 4,079 | 10 |
| Known-key search, native scoped `rg` | 5 | 5 | 47 | 5 |
| Ephemeral search, native / tokf | 0 | 0 | 4,032 | 5 |
| Ephemeral search, Stage 1 / Stage 2 | 0 | 5 | 4,087 | 10 |
| Ephemeral search, RTK OSS | 0 | 5 | 2,326 | 10 |
| Large read, Stage 1 / Stage 2 | 5 | 5 | 1,003 | 5 |
| Large read, native | 0 | 5 | 4,066 | 10 |
| Repeat and edit, Stage 1 / Stage 2 | 0 | 5 | 1,935 | 20 |
| Repeat and edit, native | 5 | 5 | 9,008 | 20 |
| Slow success and failure, all tested arms | 5 | 5 | 376–3,013 | 5 |
| Terse success, all tested arms | 5 | 5 | 20 | 5 |

The real Jest runner fixture used two failing tests, each with one changed value among 48 object properties. Stage 2 kept both exact value pairs, titles, and source locations in all five first responses. RTK and Stage 1 completed the evidence after one recovery in all five blocks. tokf's raw recovery exceeded the shared projection and did not restore the required pair within that cap.

For a known search key, native scoped `rg` returned the exact record in 47 projected bytes. That result assumes the caller already knows the key. Stage 1 and Stage 2 broad search displayed the raw archive pointer and needed one additional recall command. On the ephemeral file case, the file was gone before recovery. Stage 1, Stage 2, and RTK recovered from retained evidence in all five blocks.

The repeat-and-edit rows have four calls per block, for 20 calls per arm. The expected second result was reused only within the unchanged session after its raw-output SHA matched the prior result. It was not counted as an extra recovery. Five blocks are a screening sample. Some workflows have native commands that answer the task with fewer bytes, and the Esuna repeat behavior was already present before this screen. The sample does not estimate arbitrary production task frequency.

## Stage 4 — streaming comparison

The scripted Stage 4 table uses the same hardened Esuna binary from commit `631fba8` for buffered, live, and disabled arms. Five randomized blocks covered a failing test and a passing Cargo-shaped fixture with a diagnostic written to stderr before 120 repetitive test lines.

| Case | Arm | First required evidence / 5 | Median first-evidence time | Median total time | Median projected bytes |
|---|---|---:|---:|---:|---:|
| Failure | Buffered | 5 | 429 ms | 431 ms | 389 |
| Failure | Live stderr | 5 | 103 ms | 431 ms | 389 |
| Failure | Disabled | 5 | 92 ms | 405 ms | 3,013 |
| Success | Buffered | 5 | 415 ms | 417 ms | 376 |
| Success | Live stderr | 5 | 104 ms | 434 ms | 376 |
| Success | Disabled | 5 | 90 ms | 405 ms | 3,002 |

All arms emitted the diagnostic exactly once and returned the expected status in each block. Against buffered output, live stderr advanced first evidence by about 326 ms on failure and 311 ms on success. Total time remained within the predeclared 1.05 ratio. The output stayed compact compared with the disabled control.

The comparison passed the predeclared screen: all five blocks retained the required facts and exit status, first evidence was at least 100 ms and 25% earlier than buffered, elapsed time stayed within 1.05 of buffered, and stdout remained smaller than the disabled control.

### Warm real Cargo check

A separate dependency-free local Rust crate ran actual `cargo test --offline --locked -- --nocapture --test-threads=1` with one test that flushes a diagnostic, waits 350 ms, then fails or succeeds alongside 120 passing tests. Five randomized blocks compared native Cargo, same-binary buffered Esuna, the live option, and Esuna disabled. Timing measured when the exact stderr diagnostic arrived at a local pipe.

| Case | Native | Buffered Esuna | Live stderr | Expected status and one diagnostic |
|---|---:|---:|---:|---|
| Failure | 37 ms | 412 ms | 42 ms | All 5/5 per arm |
| Success | 21 ms | 431 ms | 28 ms | All 5/5 per arm |

This probe used Stage 4 commit `087e74c`. Median failure stdout was 3,815 bytes native, 384 buffered, and 385 live. Median failure stderr was 822 bytes in both wrapped arms. Success stdout was 3,868 bytes native, 379 buffered, and 380 live. Success stderr was 611 buffered and 634 live. Live stderr was passed through once. Total elapsed time stayed within the predeclared 1.05 ratio for both cases.

An additional local shell-host smoke check used five blocks with varied arm order and a 250 ms initial result window, also on `087e74c`. The exact failure diagnostic appeared on time in native and live runs in all five blocks; buffered Esuna had not produced it by that window in any block. Every run returned status 101 and emitted the diagnostic once. This is a local pipe observation under the configured shell host. It does not establish display timing for other hosts.

A separate local host check used a 550-token result limit and two real Jest failures with a single changed `key025` value among 50 properties in each test. Across five varied-order blocks, the Stage 2 opt-in showed both titles, pairs, and source frames on all five first responses. Native output, Stage 1, RTK, and tokf did not show both complete assertions in their first response in any block. The commands all returned the expected failure status. This presence check covers one fixture and one local shell host.

## Separate scoped search check

A 3,000-line synthetic search fixture measured original bytes before any cap. All commands exited successfully.

| Command | Initial output | One recovery |
|---|---:|---:|
| Native broad `rg` | 331,899 bytes | Scoped native search returned 117 bytes |
| Esuna Stage 1 | 17,825 bytes | `recall --grep` returned 117 bytes |
| RTK OSS 1.3.0 | 2,263 bytes | `recall --grep` returned 100 bytes with the key and line, but an ellipsis truncated the payload |
| tokf 0.2.55 | Raw output | No matching `rg` filter was available |
| sqz 2.2.0 stdin postprocessor | 75,639 combined stdout and stderr bytes | `sqz recall LARK731` added 571 bytes with the full record |

This check uses a single fixture and is not a matched task estimate. It illustrates tool-specific recovery interfaces and output conventions.

## Reproduction

The runner itself can be checked without installing peer tools:

```sh
python3 -B -m unittest discover -s evals -p test_task_bench.py
```

Build the pinned baseline from an isolated archive and build the candidate in the checkout. Both use locked, offline dependencies:

```sh
baseline_dir=$(mktemp -d /tmp/esuna-baseline.XXXXXX)
git archive 95d349bea834b5c26853bfad070db6502505face Cargo.toml Cargo.lock src filters hooks |
  tar -x -C "$baseline_dir"
cargo build --release --locked --offline \
  --manifest-path "$baseline_dir/Cargo.toml" \
  --target-dir "$baseline_dir/target"
cargo build --release --locked --offline
```

Run the local scenarios with the required `rg` command available on `PATH`:

```sh
python3 -B evals/task_bench.py \
  --baseline "$baseline_dir/target/release/esuna" \
  --candidate target/release/esuna \
  --blocks 5 --seed 20261212 --host-bytes 4096 \
  --json /tmp/esuna-local-stage3.json
```

To add the streaming and disabled arms, append `--candidate-stream`. Optional pinned peer and real-Jest executables use `--rtk`, `--tokf`, and `--jest-bin`. The measured environment used RTK OSS 1.3.0, tokf 0.2.55, and Jest package 30.2.0. The Jest executable reported CLI 30.1.3. The runner records executable hashes and versions in its JSON report.

The 4,096-byte head/tail projection is simulated by the runner. It is not a model token limit or a provider measurement. Native and peer integrations are scored only on tasks whose command forms were exercised. The separate shell-host smoke result requires the same command-output host limit to reproduce.

## Decision

The local checks support the bounded first-view and latency hypotheses on the tested fixtures. They do not establish provider cost or task completion gains.

## Provenance

This report uses Stage 3 candidate commit `6cb5c4f`, Stage 4 script-run candidate commit `631fba8`, warm Cargo and shell smoke candidate commit `087e74c`, and the exact pinned baseline above. The post-review task replay preserved the recorded evidence counts and expected exits. No provider tools or paid model calls were used.
