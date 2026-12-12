# Esuna

Cache-safe command output filter for coding agents.

Rust **0.1.0**, **Apache-2.0** (see [License](#license)), unpublished (`publish = false` in `Cargo.toml`).

## What it does

Esuna is a deterministic command filter for agent hosts. A hook rewrites shell commands so each matched segment runs through `esuna <tool>`, or through `esuna --then '<shaper>' <tool>` when the segment is a single `head`, `tail`, or `grep` pipe. Esuna executes the real argv, then shrinks noisy stdout with tool-specific strategies. When filtering is lossy, it archives the raw output and appends a pointer agents can follow later. `esuna recall <hash>` restores those archived bytes. Large archives can also be searched with `esuna query`. Conversation history and transcripts are not rewritten—only the command output the host sees from the wrapped run changes. That output is a function of the raw bytes and local history state. Identical raw bytes and identical local state produce identical output, and the result is still append-only: a later run does not rewrite an earlier turn.

## Start here

You need a built `esuna` binary on your `PATH` (Cargo binary target `esuna`; build from a checkout with standard Cargo). Rust **edition 2021** matches the crate; CI uses **stable**. A coding-agent host is optional—you can exercise the CLI without one.

Rewrite a compound command (test-backed):

```bash
esuna rewrite -- cargo test && git status
# prints: esuna cargo test && esuna git status
# exit 3

esuna rewrite -- cargo test | tail -20
# prints: esuna --then 'tail -20' cargo test
# exit 3
```

Run a filtered tool directly:

```bash
esuna git status
```

Recall archived output when a pointer appears:

```bash
esuna recall <hash>
```

Forms that stay untouched (exit **1** from `rewrite`):

```bash
esuna rewrite -- ESUNA_DISABLED=1 cargo test
esuna rewrite -- cargo test | grep ok
esuna rewrite -- cargo test | wc -l
esuna rewrite -- cargo test | tail && deploy
esuna rewrite -- docker logs -f web
```

A segment whose words include `-f`, `--follow`, `-w`, or `--watch` stays unwrapped. Execute buffers the child, so a follow or watch stream would not return. The check is the word, so `docker build -f`, `git diff -w`, and `rg -w` stay unwrapped as well.

Prefix env on the command still rewrites the tool segment:

```bash
esuna rewrite -- env FOO=1 cargo test
# prints: env FOO=1 esuna cargo test
```

## Why the output shrinks this way

Esuna targets **cache-safe** filtering: shrink repetitive success noise while keeping failure bodies and diagnostics agents need for the next turn. Built-in rails include falling back to raw when a filter would yield an empty failure body, **never_worse** (show whichever of raw or filtered costs fewer estimated tokens), and skipping filtered output plus a pointer when that bundle would cost more than raw alone.

`esuna eval <session.json>` replays one session fixture. A fidelity violation exits **1**. Recorded provider usage on that single session can exit **2** for **MoreTurns** or **CacheFracture**.

`esuna eval --suite` replays every scenario under `evals/scenarios/`, then compares recorded runs under `evals/runs/` once each arm has at least that scenario's `min_runs` (5 unless the scenario says otherwise). Below that count the verdict is **not recorded** (`n=<k> (<min_runs> required)`), which is not a win. With enough runs the first match wins: **MoreTurns** (median esuna turns above median raw turns plus `--turn-tolerance`), **CacheFracture** (median cache read down and median uncached input up), **CostRegression** (median cost up and the ranges do not overlap; overlap is **inconclusive** and exits **0**), a success regression (esuna passes more than one run fewer), or **ok**. `--fail-on-regression` turns those regressions into exit **2**. Fidelity violations still exit **1**. Inconclusive, not recorded, and ok exit **0**.

Replay token figures are local **bytes ÷ 4**. Note: est_tokens is ceil(bytes/4), not a provider bill. Recorded runs are provider usage: the report shows `n` and ranges, and it does not print a percentage without that `n`. Rates in `evals/pricing.toml` are labeled placeholders until a source URL and date are attached. The suite does not call the network. Recording steps are in [evals/README.md](evals/README.md).

Checked-in scenarios, waiting on recorded runs:

| Scenario | Session | Recorded runs |
|----------|---------|---------------|
| `cargo-failure` | `evals/sessions/cargo-failure.json` | n=0 (5 required) |
| `docker-build-fail` | `evals/sessions/docker-build-fail.json` | n=0 (5 required) |
| `file-read-large` | `evals/sessions/file-read-large.json` | n=0 (5 required) |
| `git-diff-large` | `evals/sessions/git-diff-large.json` | n=0 (5 required) |
| `git-fs-flow` | `evals/sessions/git-fs-flow.json` | n=0 (5 required) |
| `grep-flood` | `evals/sessions/grep-flood.json` | n=0 (5 required) |
| `infra-flow` | `evals/sessions/infra-flow.json` | n=0 (5 required) |
| `js-flow` | `evals/sessions/js-flow.json` | n=0 (5 required) |
| `js-jest-fail` | `evals/sessions/js-jest-fail.json` | n=0 (5 required) |
| `repeat-test-loop` | `evals/sessions/repeat-test-loop.json` | n=0 (5 required) |
| `ruby-flow` | `evals/sessions/ruby-flow.json` | n=0 (5 required) |
| `ruby-rspec-fail` | `evals/sessions/ruby-rspec-fail.json` | n=0 (5 required) |
| `rust-flow` | `evals/sessions/rust-flow.json` | n=0 (5 required) |
| `terraform-plan-large` | `evals/sessions/terraform-plan-large.json` | n=0 (5 required) |

These charts count what the host sees for one fixture: the filtered body, plus a recall pointer when that pointer still costs fewer estimated tokens than the raw capture. The pointer embeds the recall directory path. This run used a path the same length as `~/.local/share/esuna/recall` (41 bytes). A longer path can tip a small shrink back to the raw capture. Colored `git diff` and `rg` only strip ANSI, so they have no pointer. `esuna filters test` passes on the same inputs. Captures that are already tight, and lossy results whose pointer would cost more than the shrink, stay off the chart.

Weighted by those token counts, every fixture in `tests/fixtures/` is 81.1% fewer estimated tokens (63219 → 11918). The small chart is 19.3% fewer (610 → 492). The large chart is 91.6% fewer (54689 → 4602). est_tokens is ceil(bytes/4), not a provider bill.

```mermaid
xychart-beta
    title "Estimated tokens the host sees"
    x-axis ["cargo test fail", "cargo test ok", "pytest fail", "git status", "git diff color", "rg color"]
    y-axis "ceil(bytes / 4)" 0 --> 200
    bar "raw" [192, 148, 122, 90, 39, 19]
    bar "filtered" [159, 104, 120, 79, 26, 4]
```

| Fixture | Raw tokens | Filtered tokens |
|---------|-----------:|----------------:|
| `tests/fixtures/cargo-test-fail.txt` | 192 | 159 |
| `tests/fixtures/cargo-test-ok.txt` | 148 | 104 |
| `tests/fixtures/pytest.txt` | 122 | 120 |
| `tests/fixtures/git-status.txt` | 90 | 79 |
| `tests/fixtures/git-diff-color.txt` | 39 | 26 |
| `tests/fixtures/rg-color.txt` | 19 | 4 |

```mermaid
xychart-beta
    title "Large captures, same estimate"
    x-axis ["rg large", "git diff large", "terraform plan", "cargo warnings"]
    y-axis "ceil(bytes / 4)" 0 --> 40000
    bar "raw" [36946, 11996, 4076, 1671]
    bar "filtered" [1149, 1877, 1153, 423]
```

| Fixture | Raw tokens | Filtered tokens |
|---------|-----------:|----------------:|
| `tests/fixtures/grep-large.txt` | 36946 | 1149 |
| `tests/fixtures/git-diff-large.txt` | 11996 | 1877 |
| `tests/fixtures/terraform-plan.txt` | 4076 | 1153 |
| `tests/fixtures/cargo-build-repeat-warnings.txt` | 1671 | 423 |
| `tests/fixtures/bundle-ok.txt` | 774 | 90 |
| `tests/fixtures/docker-compose-fail.txt` | 304 | 72 |
| `tests/fixtures/kubectl-describe.txt` | 262 | 141 |
| `tests/fixtures/docker-build-fail.txt` | 304 | 292 |
| `tests/fixtures/find-ok.txt` | 196 | 179 |
| `tests/fixtures/git-push-rejected.txt` | 106 | 100 |
| `tests/fixtures/terraform-init.txt` | 64 | 58 |

## Install, history, and drafts

`esuna init` merges one fail-open hook per host. It recognizes its own entries by a command containing `esuna hook` and leaves every other entry untouched. `--dry-run` prints unified diffs and writes nothing. The first write copies the previous file to `<file>.esuna.bak` once. Hook paths and the OpenCode plugin directory are in [docs/HOOKS.md](docs/HOOKS.md).

A filtered run then appends one history row: command class (`cargo test`, not the arguments), filter id, exit, wall time, byte counts, estimated tokens, whether the run was lossy, a recall hash, a hash of the working directory, an optional session id, and a hash of the text that was shown. The runs table does not store arguments, paths, or output text. A `last_run` row stores a hash of the session (or time window), the project, and the normalized command, plus the exit, the raw hash, and a short tail. That hash's inputs are not stored. `ESUNA_HISTORY=0` writes no database. `ESUNA_DATA_DIR` selects the directory (the file is `esuna.db`); the default is `~/.local/share/esuna/esuna.db`. A corrupt or unreadable database does not change the command's exit code. Overflow indexing is skipped in that case, so the pointer has no `query:` line; the archive is still readable. `esuna hook` and `esuna rewrite` do not open it.

`esuna gain` prints those estimates with the counts they come from. Estimated tokens are `ceil(bytes/4)`, **not a provider bill**. Recall rate is recalls divided by lossy runs, shown as both numbers.

When the matched filter allows repeat collapse, a second run can replace the shown body. All of these have to hold: the filter's repeat collapse flag is on, a previous run of the same session (or the same time window), project, and normalized command exists within 20 minutes, the exit code and raw bytes match, and stdout is not a terminal. The replacement is deterministic and has no timestamp:

```text
esuna: identical to the previous run of this command (exit=101, 12 lines, raw=0123abcd); showing the last 5 lines
```

The tail is the last five lines of the previous shown body, so the verdict is still visible if the host dropped the earlier result. `raw=` is the first eight hex characters of the raw output hash; `esuna recall` with that prefix reads the archive when one was stored. `ESUNA_COLLAPSE=0` leaves the normal output and exit code in place. User config `[collapse] mode` is `tail` (the default), `marker` (the first line only), or `off`. A missing database, a lock, or `ESUNA_HISTORY=0` does the same: no collapse, and the exit code is unchanged. `ESUNA_SESSION` on a rewritten command is the sanitized session id (`[A-Za-z0-9_-]`, at most 64 characters). Hooks add it only when the payload has a session id (`session_id` for Claude, `conversation_id` for Cursor, either field for Codex).

`esuna calibrate` computes, per filter over the last 30 days, lossy runs, recalls matched by recall hash, the recall rate, and the median token estimate. Estimated tokens are `ceil(bytes/4)`, not a provider bill. It is a dry run unless `--apply` is passed. `--apply` writes `~/.config/esuna/calibration.toml` and only records `loosen` of 1 or 2. Loosen 1 doubles head, tail, and max line caps. Loosen 2 keeps an ANSI strip and drops nothing else. Calibration never tightens a filter and never edits project filter files. A filter already at loosen 1 moves to 2 only when the recall rate since that file was written is still above the threshold. `--reset` deletes the file. The runtime reads the file and does not rewrite it.

`esuna doctor` prints the binary path and version, which hosts have hooks installed, project-filter trust, database size, the recall directory against its policy, filters flagged by calibration, and the same not-a-bill note. It exits 0 when no database and no host configs exist.

`esuna discover` reads Claude Code and Codex session logs for commands no loaded filter matches. `esuna learn "<class>"` writes a schema 2 draft under `.esuna/filters/` and does not trust it. Review the file, then run `esuna filters check` and `esuna trust` yourself.

## Boundaries

Esuna rewrites matched command segments and does not widen host permissions. Claude returns `updatedInput` and omits `permissionDecision`. Cursor returns `permission: "ask"` and never `allow`. Codex returns `permissionDecision: "allow"` only when every wrapped segment is read-only and no host deny or ask rule matches the original command; otherwise it prints nothing. `ESUNA_CODEX_AUTO_ALLOW=0` turns that allow off. A segment with exactly one `| head`, `| tail`, or `| grep` is rewritten to `esuna --then '<shaper>' <tool>` when that tool already matches a filter. `grep` is wrapped only when the filter cannot drop lines. `git diff`, `rg`/`grep`, and `lines` filters that drop nothing stay in that set: a grep pipe receives ANSI-stripped text with the budget turned off, so a cap cannot hide a match. `head` and `tail` see the budgeted body. The segment stays untouched when there is more than one pipe, the consumer is something else (`wc`, `less`, `sort`, …), the shaper uses a rejected flag (`tail -f`, `grep -q`), or the next operator is `&&` or `||` (a propagated upstream failure would change control flow). The whole command stays untouched when it mentions `PIPESTATUS` or an earlier segment is `set -o pipefail`. `esuna --then` runs the tool, feeds the filtered stdout to the shaper without a shell, and by default exits with the tool's status when that status is non-zero (`ESUNA_PIPE_STATUS=shell` keeps the shaper's status). The recall pointer is written to stderr so the shaper cannot drop it. Set `ESUNA_DISABLED=1` to skip wrapping. Hook scripts and the OpenCode plugin use `ESUNA_BIN` when that path is executable; otherwise `esuna` on `PATH`. A missing binary, or any hook error, exits **0** with empty stdout. Details and the host-doc citations are in [docs/HOOKS.md](docs/HOOKS.md).

## CLI

| Invocation | Role |
|------------|------|
| `esuna rewrite -- <command>` | Print rewritten command on stdout |
| `esuna <tool> [args...]` | Run the real tool and present filtered stdout |
| `esuna --then '<shaper>' [--] <tool> [args...]` | Filter the tool, then run `head`, `tail`, or `grep` on that stdout |
| `esuna recall <hash\|prefix\|path>` | Restore archived bytes. `--list [--json]`, `--prune`, `--lines A:B`, `--head N`, `--tail N`, `--grep RE` |
| `esuna query <hash\|prefix> <terms...>` | Search an overflow index. `--limit`, `--context`, `--max-bytes`, `--regex`, `--fts`, `--json` |
| `esuna trust [--path dir] [--yes]` | Approve repo-local `.esuna/` filters |
| `esuna trust --status [--json]` | Exit 1 when a project filter is untrusted |
| `esuna untrust [--path dir]` | Forget a project's filter approval |
| `esuna hook <agent>` | Host hook (`claude`, `cursor`, `codex`, `opencode`); reads JSON from stdin for Claude/Cursor/Codex |
| `esuna filters test\|check\|list\|which\|run` | Exercise filter files. `esuna filter` is the same command. See `docs/FILTERS.md`. |
| `esuna eval <session.json>` | Replay one session fixture |
| `esuna eval --suite <dir> --runs <dir> --pricing <file>` | Replay the suite and compare recorded runs |
| `esuna init [--agent all]` | Install host hooks. `--project` is the default. `--global`, `--dry-run`, `--uninstall`, `--yes` |
| `esuna gain [--since 7d]` | Runs, estimated tokens, and recall rate. `--by filter\|command\|project`, `--json` |
| `esuna discover` | Unmatched commands from host session logs |
| `esuna learn <class>` | Write an untrusted filter draft under `.esuna/filters/` |
| `esuna history clear` | Delete history rows. `prune --older-than 90d` drops old rows |
| `esuna calibrate [--since 30d]` | Dry-run recall stats. `--apply` writes calibration. `--reset` deletes it. `--min-runs`, `--threshold`, `--json` |
| `esuna doctor` | Binary, hooks, trust, database, recall, and calibration |
| `-h` / `--help`, `-V` / `--version` | Help or `esuna <version>` |

`esuna hook opencode -- <command>` is used when the host passes a command argument (OpenCode plugin).

Eval:

```text
usage: esuna eval <session.json> [--raw-usage <file> --filtered-usage <file>]
usage: esuna eval --suite <dir> --runs <dir> --pricing <file> [--min-runs N] [--turn-tolerance N] [--json] [--fail-on-regression]
```

Filters:

```text
usage: esuna filters <test|check|list|which|run>
```

`esuna filter` is an alias. Schema 2 and the stage list are in `docs/FILTERS.md`.

### Exit codes

| Code | When |
|------|------|
| **0** | Help, version; successful hook; `filters test` ok; `eval` ok, not recorded, or inconclusive |
| **1** | `rewrite` untouched; `filters test` failures; `eval` fidelity violations; dispatch error; `trust` without `--yes` off a terminal; `trust --status` when a project filter is untrusted |
| **2** | Execute missing command; unsupported `--then` shaper; `eval` MoreTurns, CacheFracture, CostRegression, or a success regression (`--fail-on-regression` for the suite) |
| **3** | `rewrite` produced a rewritten command |
| **127** | Child spawn failure |
| *(tool)* | Successful execute/passthrough returns the child exit code |
| **128+signal** | Unix signal exit |

## Hosts

| Agent | Hook script | In-repo wiring |
|-------|-------------|----------------|
| Cursor | `hooks/cursor/esuna-rewrite.sh` → `exec "$bin" hook cursor` | `.cursor/hooks.json` `preToolUse`, matcher Shell |
| Codex | `hooks/codex/esuna-rewrite.sh` → `exec "$bin" hook codex` | `.codex/hooks.json` `PreToolUse`, matcher Bash |
| Claude | `hooks/claude/esuna-rewrite.sh` → `exec "$bin" hook claude` | Script present; no root Claude hooks config in this repository |
| OpenCode | `hooks/opencode/esuna.ts`, plugin id `esuna`, default export `EsunaOpenCodePlugin` | Calls `esuna hook opencode -- <command>` before execute on tools named `bash` or `shell`; uses `ESUNA_BIN` when executable, else `esuna` on `PATH`; skips when `ESUNA_DISABLED === "1"` |

Cursor’s hook response uses permission **ask** (never **allow**). Codex returns **allow** only for a read-only rewrite, with the reason `esuna rewrite of a read-only command; host approval still applies`. A denied command produces no hook output. `ESUNA_HOOK_DEBUG=1` prints one JSON decision line on stderr.

Example stdin hook:

```bash
esuna hook claude
```

OpenCode with explicit command:

```bash
esuna hook opencode -- rg pattern src
```

## Filters

Built-in rules (from filter metadata):

| id | description | strategy | tool |
|----|-------------|----------|------|
| cargo-test | Drop cargo test compile chatter and passing tests. Keep failure bodies. | rust-test | cargo test |
| go-test | Drop passing Go tests. Keep FAIL blocks and the package result. | go-test | go test |
| pytest | Drop pytest progress dots and section banners. Keep assertion text and file:line. | pytest | pytest |
| node-test | Drop passing node:test and vitest lines. Keep failures, counts, and assertion errors. | node-test | node --test |
| compiler | Drop compile progress. Keep diagnostics and file spans. | compiler | compiler |
| linter | Strip ANSI from linters. A clean JSON array stays when a summary would be larger. | linter | ruff |
| git-status | Keep branch, dirty paths, and untracked files. Drop git's hint lines. | git-status | git status |
| git-log | Keep commit hash, date, and subject. A patch log is only ANSI-stripped. | git-log | git log |
| git-diff | Strip ANSI from git diff and git show. Cap large diffs and keep hunk headers. | git-diff | git diff |
| pkg | Drop package-install timing. Keep errors and the final summary. | drop, budget | npm install |
| grep | Strip ANSI from rg and grep. Cap long match lists and keep failure lines. | grep | rg |
| docker-build | Drop BuildKit progress. Keep the failing step, Dockerfile lines, and the image id. | strip_ansi, replace, drop, dedup, short_circuit, budget | docker build |
| docker-ps | Squeeze docker ps, images, volume, and network tables. | strip_ansi, replace, budget | docker ps |
| docker-logs | Fold repeated docker log lines and cap the head and tail. | strip_ansi, dedup, budget | docker logs |
| docker-compose | Drop image-pull progress. Keep service status and errors. | strip_ansi, drop, dedup, budget | docker compose |
| kubectl-get | Squeeze kubectl get tables and cap the row count. | strip_ansi, replace, budget | kubectl get |
| kubectl-describe | Keep status, last state, exit code, and events. | strip_ansi, keep, dedup, budget | kubectl describe |
| kubectl-logs | Fold repeated kubectl log lines and cap the head and tail. | strip_ansi, dedup, budget | kubectl logs |
| kubectl-apply | Keep resource results, server errors, and rollout status. | strip_ansi, dedup, budget | kubectl apply |
| terraform-plan | Drop refresh noise and unchanged attributes. Keep resource actions and the summary. | strip_ansi, drop, budget | terraform plan |
| terraform-init | Collapse a successful init. Keep error text. | strip_ansi, drop, short_circuit | terraform init |

**Match shapes** (illustrative): `cargo test` (optional toolchain prefix); `go test`; `pytest` or `python -m pytest`; `vitest` or `node --test`; `cargo build|check|clippy`, `go build`, `tsc`, `mypy`; `ruff`, `eslint`, `golangci-lint`; `git status`; `git log`; `git diff` or `git show`; `npm`/`pnpm`/`yarn` install and `cargo fetch`; `rg` or `grep`; `docker build` or `docker buildx build`; `docker ps`, `docker images`, `docker volume ls`, `docker network ls`; `docker logs`; `docker compose` or `docker-compose` `up|ps|logs|build|pull`; `kubectl get|describe|logs` and `kubectl apply|delete|rollout`; `terraform` or `tofu` `plan|apply` and `init|validate|fmt`.

**Strategies**: `rust-test`, `go-test`, `pytest`, `node-test`, `compiler`, and `pkg` drop noisy lines and keep failures. `linter` strips ANSI and on exit 0 may emit `ok_line` or `{tool}: clean` unless a clean JSON array is smaller. `git-status` shortens a clean tree and drops hint lines. `git-log` keeps hash, date, and subject unless `-p`/`--patch` (then ANSI-strip only). `git-diff` and `grep` strip ANSI, then apply a budget. `lines` is keep/drop regex mode. Unknown strategy returns raw unless the filter sets `[budget]`.

**Budgets.** Schema version stays `1`. A filter may add a `[budget]` table; every field is optional. Built-in strategies also have defaults when the table is absent. `max_lines` and `max_bytes` cap ordinary lines (`0` means unlimited). `head` and `tail` are how many of those lines to keep from each end. `context` keeps that many neighbours around a must-keep line. `max_line_len` shortens a non-reserved line to N characters plus `…[+K chars]`. `dedup` is `off`, `consecutive`, or `global`. A run folds only when it repeats at least `dedup_min` times (default 3).

Must-keep lines bypass `max_lines`, `max_bytes`, and `max_line_len`. On a non-zero exit a line is must-keep when it has a `file:line`, a failure marker (`panicked at`, `assertion`, `AssertionError`, `Traceback`, `FAILED`, the word `FAIL`, a line-start `error`, pytest `E  ` lines, `--- FAIL:`, `✖`, `fatal:`, `Exception`), a summary (`test result:`, `Tests:`, `Ran N tests`, `N passed` / `N failed`), a security term, or an identifier (standalone 7–40 hex token, UUID, ticket id). On exit 0 only failure markers and security terms are reserved, so a successful `rg` listing can still be capped. Reserved lines fold only as consecutive duplicates. On a non-zero exit, reserved lines and their context stay even when they exceed `max_lines`.

The omission marker is `… [N lines omitted]`. A capped diff uses `… [N lines omitted in hunk]` and always keeps `diff --git`, `index`, `---`, `+++`, and `@@` lines. `git diff` also keeps at most 150 changed lines per file; inputs under that cap and the 800-line cap stay byte-identical. A fold leaves the first copy with a `  (×N)` suffix. Blank lines are not folded, so section breaks stay put. Omitting or folding anything is lossy, so the recall pointer is appended only when the shown text plus the pointer still costs no more estimated tokens than the raw output. The empty-failure and never-worse rails still apply.

Built-in caps: `grep` keeps 200 lines (head 120, tail 40), truncates at 300 characters, and folds consecutive repeats. `git diff` uses the hunk cap above. `rust-test`, `go-test`, `pytest`, `node-test`, `compiler`, and `pkg` keep 400 lines (head 60, tail 80, context 2) and fold repeats globally. `git-log`, `git-status`, and `linter` only fold consecutive repeats.

**Overrides** load from `$ESUNA_FILTERS`, then trusted project files (`.esuna/filters.toml` and sorted `.esuna/filters/*.toml`), then `~/.config/esuna/filters.toml`. A later source replaces an earlier filter with the same `id`. Project files load only after `esuna trust` records their SHA-256. Schema: `schema_version = 1` with fields `id`, `description`, `match`, `strategy`, `tool`, and optional `ok_line`, `drop`, `keep`, `filter_stderr`, `tests`, and `[budget]`. `.gitignore` does not ignore `.esuna/` or recall storage.

## Configuration

| Variable / path | Purpose |
|-----------------|--------|
| `ESUNA_DISABLED=1` | Skip wrapping (rewrite and hooks) |
| `ESUNA_RECALL_DIR` | Archive directory for lossy filter output |
| `ESUNA_FILTERS` | Extra or override filter TOML (user-controlled; no trust prompt) |
| `ESUNA_BIN` | Absolute path to `esuna` for hooks when executable |
| `ESUNA_PIPE_STATUS` | `propagate` (default) exits with the tool status when it is non-zero, otherwise the shaper status. `shell` exits with the shaper status only. `propagate` is deliberately not POSIX, so an upstream failure is not hidden by `tail` or `head` |
| `ESUNA_TRUST_FILE` | Project-filter trust store (default `$HOME/.config/esuna/trust.json`) |
| `ESUNA_NO_PROJECT_FILTERS=1` | Ignore `.esuna/` filters even after they are trusted |
| `ESUNA_CONFIG` | User config TOML (default `$HOME/.config/esuna/config.toml`) |
| `ESUNA_RECALL_MAX_BYTES` | Cap on the archive directory (default 256 MiB) |
| `ESUNA_RECALL_MAX_ENTRY_BYTES` | Max uncompressed size of one archive entry (default 32 MiB) |
| `ESUNA_RECALL_TTL_DAYS` | Delete archived output older than this many days (default 14) |
| `ESUNA_RECALL_COMPRESS` | `1` (default) stores gzip, `0` stores plain bytes |
| `ESUNA_RECALL_REDACT` | `1` (default) redacts secrets before they are archived, `0` stores verbatim |
| `ESUNA_CODEX_AUTO_ALLOW=0` | Do not emit a Codex `allow` for a read-only rewrite |
| `ESUNA_HOOK_DEBUG=1` | Print one JSON hook decision line on stderr |
| `ESUNA_SESSION` | Session id added by a hook. Collapse uses the sanitized value |
| `ESUNA_COLLAPSE=0` | Do not replace a repeated run |
| `ESUNA_COLLAPSE_WINDOW_SECS` | Repeat window in seconds (default 1200) |
| `~/.config/esuna/calibration.toml` | User-level loosen flags written by `esuna calibrate --apply` |

**Recall directory** (first match): `ESUNA_RECALL_DIR` if set and non-empty; else `$HOME/.local/share/esuna/recall` when `HOME` is set; else `.esuna/recall`.

An entry larger than the per-entry cap is not stored; the host sees the original output. After a successful store, esuna prunes expired files and then the oldest files until the directory is within the size cap, at most once every 10 minutes. `esuna recall --prune` prunes immediately. The entry just written, `<dir>/eval/`, and dotfiles are kept.

User config is `[recall]` in `$ESUNA_CONFIG` or `$HOME/.config/esuna/config.toml` (`max_total_bytes`, `max_entry_bytes`, `ttl_days`, `compress`, `redact`). `[collapse] mode` in that file is `tail`, `marker`, or `off`. There is no project-level config file. Environment variables override the file. A config that does not parse is ignored and the defaults above apply.

**Project filters.** The project root is the nearest ancestor of the working directory that contains `.esuna/`, never `$HOME` itself. `esuna trust` records the SHA-256 of each project filter file under the canonical root. Editing a file or adding a new one clears that approval. A `.esuna` symlink that resolves outside the root is not trusted. Nothing is auto-trusted. Untrusted files are skipped on `rewrite`, `hook`, and normal execution; `esuna trust --status` reports each file as `trusted`, `untrusted (new)`, or `untrusted (modified)` and exits 0 only when every file is trusted or there are none. Off a terminal, `esuna trust` exits 1 unless `--yes` is passed. `$ESUNA_FILTERS` and `~/.config/esuna/filters.toml` do not use this gate.

Pointer line format. `bytes` and `lines` describe the original command output. `redacted=N` is appended when the archived copy replaced N secrets:

```text
raw: {path} bytes={n} lines={n} exit={exit_code}
raw: {path} bytes={n} lines={n} exit={exit_code}  redacted={n}
query: esuna query {hash8} "<terms>" | esuna recall {hash8} --lines A:B
```

The `query:` line is present only when an overflow index exists for that archive. `"<terms>"` and `A:B` are literal placeholders. `hash8` is the first eight hex characters of the recall hash.

Redaction runs only on bytes written to the archive, never on output shown to the host. It is best-effort (common cloud, GitHub, Slack, JWT, bearer, private-key, URL-credential, and assignment shapes). A redacted archive is not byte-identical to the original command output; `redacted=N` is how the agent can tell.

## Searching overflow

When an archived entry is at least 12288 bytes, or the text shown to the host omitted lines, esuna indexes the redacted archive in the same SQLite file (`user_version` 3). Version 3 keeps the overflow tables and adds `session` and `shown_hash` on `runs`, plus `last_run`. Indexing is best-effort. If the database is missing, locked, newer than this build, or `ESUNA_HISTORY=0`, the command's exit code is unchanged, the archive is still written, and the pointer has no `query:` line.

`esuna query <hash|prefix> <terms...>` searches that index and prints matching chunks. It does not change anything already shown. Terms are split on whitespace and each one is quoted for FTS5, so characters such as `"`, `*`, `:`, and `-` are literals. `--fts` passes the terms through as raw FTS5 syntax. `--regex` scans that document's chunks with a regular expression instead. Porter and trigram rankings are fused with reciprocal rank fusion. `--limit` defaults to 5, `--context` to 2 lines from the archive, and `--max-bytes` to 4000. A hit looks like `[L120-148 · score 0.031]` followed by the chunk text. If more hits were dropped, the output ends with `… [N more hits; raise --limit]`. No matches prints `no matches` and exits 0. An unknown hash exits 1 with `no overflow index for <hash>` on stderr. An ambiguous prefix exits 1.

`esuna recall <hash> --lines A:B` prints that inclusive range of the archive. `--head N`, `--tail N`, and `--grep RE` also slice the archive file and do not consult the index. Pruning an archive file deletes its index rows. `esuna hook` and `esuna rewrite` still do not open the database.

## Architecture

```mermaid
flowchart TD
  H[Host PreToolUse hook] --> R["esuna hook agent"]
  R --> RW[Rewrite matched segments]
  RW --> X[Host runs the rewritten command]
  X --> E["esuna tool runs the real argv"]
  E --> P[strategies present]
  P -->|lossless or lower estimate| S[Show that output]
  P -->|lossy shrink| A["Archive raw bytes and append a pointer"]
  A --> L["Later: esuna recall hash prints the archive"]
  A --> Q["Large or line-omitting archives: FTS5 index, esuna query"]
```

## Develop

This checkout also vendors [Eidolons](https://github.com/Rynaro/eidolons) (`eidolons.yaml`, `AGENTS.md`, `.eidolons/`) so agents can work on Esuna. That cortex is development infrastructure, not the product.

CI on `ubuntu-latest` and `macos-14` (stable, with an MSRV 1.80 check) runs:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo run --locked --quiet -- filters test
cargo run --locked --quiet -- eval evals/sessions/cargo-failure.json
cargo run --locked --quiet -- eval --suite evals/scenarios --runs evals/runs --pricing evals/pricing.toml --fail-on-regression
```

Session fixtures for `esuna eval` live under `evals/sessions/`. Validate filters and a session locally:

```bash
esuna filters test
```

```bash
esuna eval <session.json>
```

## Status

- Version **0.1.0**, early and unpublished (`publish = false`).
- No `cargo install` or crates.io story in-tree.
- Licensed under Apache-2.0 (`LICENSE`). `Cargo.toml` records the repository, homepage, and MSRV 1.80.

## Related projects

- [Eidolons](https://github.com/Rynaro/eidolons) — portable team of named AI specialists
- [Magicite](https://github.com/Rynaro/magicite) — local-first skill registry/router
- [Crystalium](https://github.com/Rynaro/crystalium) — persistent memory for MCP agents

## License

Apache License 2.0. See [LICENSE](LICENSE). Copyright 2026 Henrique A. Lavezzo.

<!-- provenance: scout sources — Cargo.toml, src/, filters/, hooks/, .github/workflows/ci.yml -->