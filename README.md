<p align="center">
  <img src="assets/esuna.png" alt="Esuna" width="200">
</p>

<p align="center">Keep useful command output. Skip the repetition.</p>

Put `esuna` before a command you already use.

```sh
esuna cargo test
```

Esuna keeps failures visible, trims repetitive output, and preserves exit status. The 0.15.0 release adds bounded records and diagnostics for JSON.

```sh
printf '%s\n' '{"results":[{"id":17,"status":"failed"}]}' |
  esuna records --at /results --where /status '"failed"' --select /id --select /status
```

See the [compatibility guide](docs/COMPATIBILITY.md) for schemas, limits, upgrades, and install verification.

| Measure | Before | With Esuna | Scope |
|---|---:|---:|---|
| [Estimated output tokens](evals/README.md#reproducing-replay-aggregates) | 131,440 | 12,827 | 14 replays, 90.2% fewer |
| [Complete Jest first responses](evals/LOCAL_BENCHMARK.md#stage-3-task-results) | 0/5, previous Esuna | 5/5, opt-in | Two failures, simulated 4,096-byte display limit |
| [Cargo failure diagnostic](evals/LOCAL_BENCHMARK.md#warm-real-cargo-check) | 412 ms, buffered | 42 ms, live | Median time to local pipe, controlled 350 ms delay |

The median byte reduction was 41.9%. Large inputs skew the total. The `ceil(bytes / 4)` estimate is not a provider bill. Jest and Cargo improvements are opt-in with `ESUNA_JEST_ASSERTIONS=1` and `ESUNA_CARGO_LIVE_STDERR=1`. [See command examples](assets/output-comparison.svg).

Esuna works from the shell and supports Claude Code, Codex, Cursor, and OpenCode. Host readiness checks inspect local configuration without starting a host.

<p align="center"><a href="#quick-start">Quick start</a> · <a href="#agent-setup">Agent setup</a> · <a href="docs/COMPATIBILITY.md">Compatibility</a> · <a href="docs/REFERENCE.md">Reference</a> · <a href="evals/README.md">Evaluations</a> · <a href="docs/ROADMAP.md">Roadmap</a></p>

## Quick start

Install 0.15.0 from source with Git and Rust 1.80 or newer, or use a verified platform package when one is published. See the [compatibility guide](docs/COMPATIBILITY.md#install-and-verify-packages).

```sh
git clone https://github.com/Rynaro/esuna.git
cd esuna
cargo install --locked --path .
```

From the Esuna checkout, try the Git status filter on a sample with two changed files.

```sh
esuna filters run git-status < tests/fixtures/git-status.txt
```

```text
On branch master
Changes not staged for commit:
	modified:   a.txt

Untracked files:
	b.txt
```

This two-file fixture filters from 357 bytes to 92. A fresh checkout has no changes, so your own `esuna git status` output will differ.

Try `esuna cargo test`. Built-in filters cover Git, tests, builds, linters, and search. See the [filter guide](docs/FILTERS.md).

For numbered `rg` results, try `ESUNA_SEARCH_RUNS=1 esuna rg -n pattern src`, `ESUNA_SEARCH_RUNS=sample esuna rg -n pattern logs/*.log`, or `esuna --focus 'id=12345' --focus 'id=67890' -- rg -n session logs/` to prioritize known literals. See the [search preview guide](docs/REFERENCE.md#optional-numbered-search-preview).

## Why use it

| Command | What the built-in filter keeps | What it trims |
|---|---|---|
| `esuna cargo test` | Test failures, summaries, and useful diagnostics | Passing-test chatter |
| `esuna git status` | Branch, changed files, and untracked files | Git hint text |
| `esuna pytest` | Assertion details and file locations | Progress dots and section banners |
| `esuna rg pattern src` | Search matches and failure lines | ANSI color and, for long lists, excess matches |

Esuna shows original output if filtering could hide a failure or if the summary plus recall pointer would cost more. When output is shortened, retrieve it with `esuna recall <path>` using the path printed after `raw:`. Invalid UTF-8 or NUL in either stream passes both through unchanged without storage. `esuna query` preserves complete matching lines within its cap or reports when none fit. Repeat `--fixed-strings` in `esuna recall` for known literals, then use `--page` and its returned `--cursor` to page through matches. `--page-session` keeps one validated archive snapshot in memory while you request each page.

Archives redact common secret formats on a best-effort basis by default. Recovered text can differ if a secret was redacted. Read about [output recall and privacy](docs/REFERENCE.md#output-recall-and-privacy).

Check local history with `esuna gain --since 7d`.

Replay the grep scenario offline.

```sh
esuna eval evals/sessions/grep-flood.json
```

This scenario includes one recall line, and its byte estimate varies with the local archive path. No provider run is recorded. See the [evaluation guide](evals/README.md).

## Agent setup

Install a project hook to have a supported host wrap matching commands. Esuna supports `claude`, `codex`, `cursor`, and `opencode`. Preview Codex setup first.

```sh
esuna init --agent codex --dry-run
```

Apply the setup if the diff looks right.

```sh
esuna init --agent codex
```

Check the selected host's configuration on disk.

```sh
esuna doctor --agent codex --json --check
```

`esuna init` defaults to all supported agents at project scope. Hook errors fail open, and hooks do not widen permissions. See [hook setup and behavior](docs/HOOKS.md).

Set `ESUNA_DISABLED=1` to skip wrapping. See [all hook options](docs/HOOKS.md#install-with-esuna-init).

## For contributors

Esuna is not published to crates.io. Run these common local checks.

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo run --locked --quiet -- filters test
```

Project filters under `.esuna/` require explicit approval with `esuna trust`. Learn how to [write and test filters](docs/FILTERS.md) or read the [CLI and behavior reference](docs/REFERENCE.md).

[Changelog](CHANGELOG.md) · [Apache 2.0 license](LICENSE) · Copyright 2026 Henrique A. Lavezzo.
