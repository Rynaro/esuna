<p align="center">
  <img src="assets/esuna.png" alt="Esuna" width="200">
</p>

<p align="center">Keep useful command output. Skip the repetition.</p>

<p align="center">
  <img src="assets/output-comparison.svg" alt="Use fewer tokens. Keep accuracy. Four local command replays show estimated tokens before and after filtering. Across 14 scenarios, estimated output tokens fell from 131,440 to 12,827, 90.2% fewer. A separate two-task pilot recorded 12/12 correct fields with and without Esuna and session tokens of 27,368 raw versus 27,339 with Esuna." width="100%">
</p>

Across [14 local replay scenarios](evals/README.md#reproducing-replay-aggregates), estimated output tokens fell **90.2%** from 131,440 to 12,827, including recall pointers and hints. The median byte reduction was **41.9%**, with large generated inputs driving the total. A [separate two-task pilot](evals/README.md#small-accuracy-pilot) recorded 12/12 correct fields with and without Esuna. The chart estimates tokens with `ceil(bytes / 4)`. This is not a provider bill.

Put `esuna` in front of a command you already use.

```sh
esuna cargo test
```

Esuna runs the command, preserves its exit status, and trims repetitive output while keeping failures and useful diagnostics. Coding agents carry less noise between steps, and earlier conversation turns stay intact.

Esuna works from the shell and supports Claude Code, Codex, Cursor, and OpenCode.

<p align="center"><a href="#quick-start">Quick start</a> · <a href="#agent-setup">Agent setup</a> · <a href="docs/REFERENCE.md">Reference</a> · <a href="evals/README.md">Evaluations</a></p>

## Quick start

Install Esuna from source. You need Git and the stable Rust toolchain with Cargo. Rust 1.80 or newer is required.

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

The fixture has two changed paths. The filtered body is 92 bytes, down from 357. A fresh checkout has no file changes, so your own `esuna git status` output will differ.

Now try a normal command such as `esuna cargo test`. Esuna includes filters for Git, Python and Node tests, builds, linters, and search. The [filter guide](docs/FILTERS.md) lists them all.

## Why use it

| Command | What the built-in filter keeps | What it trims |
|---|---|---|
| `esuna cargo test` | Test failures, summaries, and useful diagnostics | Passing-test chatter |
| `esuna git status` | Branch, changed files, and untracked files | Git hint text |
| `esuna pytest` | Assertion details and file locations | Progress dots and section banners |
| `esuna rg pattern src` | Search matches and failure lines | ANSI color and, for long lists, excess matches |

If filtering could hide a failure body, Esuna shows the original output. It also shows the original when the shorter output plus its recall pointer costs more by Esuna's estimate. When output is archived, use the path printed after `raw:` with `esuna recall`.

Archives redact common secret formats on a best-effort basis by default. Recovered text can differ if a secret was redacted. Read about [output recall and privacy](docs/REFERENCE.md#output-recall-and-privacy).

Check your own local history and estimates with this command.

```sh
esuna gain --since 7d
```

Esuna estimates tokens as `ceil(bytes / 4)`. This is an estimate from output size, not a provider bill.

Replay the grep scenario with the following command.

```sh
esuna eval evals/sessions/grep-flood.json
```

The fixture replay includes one recall line. Its estimate can vary with the local archive path length. No provider run is recorded for this scenario. See the [evaluation guide](evals/README.md) for more.

## Agent setup

To have a supported coding-agent host wrap matching commands, install a project hook from the repository where you want to use Esuna. A hook is a small host configuration that lets Esuna inspect a command before the agent runs it. The supported host IDs are `claude`, `codex`, `cursor`, and `opencode`. Preview the Codex setup first.

```sh
esuna init --agent codex --dry-run
```

Apply the setup if the diff looks right.

```sh
esuna init --agent codex
```

`esuna init` defaults to all supported agents at project scope. Hook errors fail open with empty output. Hooks do not widen host permissions. See [hook setup and behavior](docs/HOOKS.md).

Set `ESUNA_DISABLED=1` to skip wrapping. See [all hook options](docs/HOOKS.md#install-with-esuna-init).

## For contributors

Esuna is an early Rust project, version 0.1.0, and is not published to crates.io. Run these common local checks.

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo run --locked --quiet -- filters test
```

Project filters under `.esuna/` require explicit approval with `esuna trust`. Learn how to [write and test filters](docs/FILTERS.md) or read the [CLI and behavior reference](docs/REFERENCE.md).

[Changelog](CHANGELOG.md) · [Apache 2.0 license](LICENSE) · Copyright 2026 Henrique A. Lavezzo.
