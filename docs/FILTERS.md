# Filter DSL

Esuna filters are TOML files. Schema 1 is the original strategy file. Schema 2 is an ordered list of stages. The engine, not the file, enforces the safety rails below.

`est_tokens` in `esuna filters run` is `ceil(bytes/4)`, not a provider bill.

## Schema 1

```toml
schema_version = 1
id = "example"
description = "What this filter keeps."
match = '^tool\b'
strategy = "lines"
tool = "tool"
ok_line = "tool: ok"          # optional
filter_stderr = false         # optional
drop = ['^noise']             # optional, lines strategy
keep = []                     # optional, lines strategy

[budget]                      # optional; fields match the budget stage
max_lines = 200

[[tests]]
name = "keeps the error"
exit = 1
input = "noise\nerror: bad\n"
expected = "error: bad\n"
```

`filter_stderr` defaults to false for `git-status`, `git-log`, `git-diff`, and `grep`, and true otherwise. Unknown keys are a parse error. `stages` is empty for schema 1, and `apply` still dispatches on `strategy`.

## Schema 2

```toml
schema_version = 2
id = "docker-build"
description = "Drop BuildKit progress. Keep errors and the image id."
match = '^docker\s+(?:buildx\s+)?build\b'
tool = "docker build"
ok_line = "docker build: ok"   # optional
filter_stderr = true           # optional, default true
# allow_failure_short_circuit = true   # optional, default false; built-ins must not set it

[[stage]]
kind = "strip_ansi"

[[tests]]
name = "success collapses"
exit = 0
input = "…"
expected = "docker build: ok\n"
```

There is no top-level `strategy`, `drop`, `keep`, or `[budget]`. Those are stages. A file needs at least one `[[stage]]` and at most 32. Unknown `kind` or key is a parse error.

`allow_failure_short_circuit` is the only switch that lets `short_circuit` run when the command exit is non-zero. Built-in files in `filters/*.toml` must not set it.

## Stages

Stages run in file order. They do not read the environment, the clock, or the filesystem. Patterns use the `regex` crate (linear time), are at most 2000 characters, and a stage has at most 64 patterns.

| kind | fields | behavior |
|---|---|---|
| `strip_ansi` | — | Strip CSI color sequences. This is the only stage that can change bytes and still be lossless. |
| `replace` | `pattern`, `with` | `replace_all` on each line. `with` uses `$1` for capture groups. |
| `drop` | `patterns`, optional `exit` | Remove a line that matches any pattern. `exit` runs the stage only for that command status. |
| `keep` | `patterns`, optional `exit` | Keep a line only when it matches any pattern. `exit` runs the stage only for that command status. |
| `dedup` | `mode` = `off` \| `consecutive` \| `global`, `min` = 3 | The budget engine's dedup. Blank lines are not folded. A folded line keeps the first copy and a `  (×N)` suffix. |
| `short_circuit` | `when`, `unless`, `emit`, `exit` = 0, optional `command` | When `when` matches the whole text and `unless` does not, replace the text with `emit` plus a newline. `{0}` is the first capture group. Fires only when the command exit equals `exit`. `command` is a regex the command must also match. |
| `budget` | `max_lines`, `max_bytes`, `head`, `tail`, `context`, `max_line_len`, `dedup`, `dedup_min`, optional `min_lines` | The budget engine: reserve must-keep lines, keep head/tail, fold, and emit `… [N lines omitted]` for the gap. When `min_lines` is set, an input of at most that many lines stays byte-identical. |
| `context_trim` | `keep_context` = 1, `min_lines` = 400 | Above `min_lines`, drop unified-diff context lines farther than `keep_context` from a `+` or `-` change in the same hunk. At or under `min_lines`, the bytes stay identical. Never edits `diff --git`, `index`, `---`, `+++`, `@@`, `+`, `-`, or `\ No newline` lines. Skipped when the output is piped to grep. |
| `group_paths` | `min_lines` = 60 | Above `min_lines`, consecutive paths in one directory collapse once there are at least 3: `dir/ (N): a, b, c`. Fewer than 3 stay as full paths, in input order. `find:`, `error:`, `fatal:`, and `warning:` lines stay put. At or under `min_lines`, the bytes stay identical. |
| `strategy` | `name` | Run one built-in Rust strategy (`rust-test`, `go-test`, `pytest`, `node-test`, `compiler`, `linter`, `git-status`, `git-log`, `git-diff`, `grep`, `pkg`, `lines`). |

On a non-zero exit, a line `budget::is_must_keep` would reserve is put back if `drop`, `keep`, or `replace` removed or rewrote it. `dedup` and `budget` keep their own reservation rules. `short_circuit` does not fire on a non-zero exit unless `allow_failure_short_circuit` is true.

Line endings are preserved (`\n` or `\r\n`, including a missing final newline). An empty input stays empty.

Fidelity is lossless when the text is unchanged or the only changes came from `strip_ansi` (including a `strategy` whose own result is lossless). Any other change is lossy.

## Rails the file cannot turn off

These still run in `present` after the stages:

- A non-zero exit with an empty filtered body shows the raw text.
- `never_worse` falls back to the raw text when the filtered body costs more estimated tokens than the original.
- A lossy body is archived and a pointer is appended only when the body plus pointer costs no more estimated tokens than the original.

A schema 2 filter may feed `grep` only when every stage is `strip_ansi`, `context_trim`, or a `git-diff` / `grep` strategy. `context_trim` does not run on that pipe, and those strategies leave their budget off, so grep still sees every line.

### Built-in search listings

Built-in `rg` and `grep` preserve fitting listings instead of applying head/tail caps before checking whether the listing exceeds the active cap. Defaults are 200 rows, head 120 and tail 40. Lossy changes archive only when they save at least 250 estimated tokens and 20% of the full ANSI-stripped listing, including the displayed pointer and any query hint. The optional hint may be omitted to fit. If even the bare pointer misses the threshold, Esuna shows the cleaned listing and does not archive it. Listings over 200 rows may remain intact when savings are marginal.

Per-line shortening and duplicate folding remain candidates. `esuna filters run` previews only the body and skips the final pointer calculation. Custom filters retain existing behavior.

### Built-in long output summaries

On a successful, unpiped command with the default filters, Esuna can summarize an oversized single-file `cat` or `bat` output above 1,200 lines and ordinary over-budget `git diff` or `git show` hunks. It uses exact run descriptions for 12 or more identical lines, or one advancing decimal field. Descriptions keep literal endpoints, ranges and padding or repeat counts, outliers, and nearby context. If a description cannot fit within the output budget, the existing fallback applies.

For a successful `cargo test` with at least three recognized groups and matched counts, Esuna reports totals and each group's count and timing. It preserves ignored-test names and diagnostics. Failure behavior is unchanged. These summaries use the existing archive safeguards and must save at least 20% against the prior preview body estimate before they are shown.

## Tests

`[[tests]]` accepts `name`, `input`, `exit` (default 0), and `command`. Assert with `expected` (exact) and/or `expected_contains` / `expected_absent`. Optional `max_lines` and `max_est_tokens` cap the rendered body.

## `esuna filters`

`esuna filter` is the same command.

| command | behavior |
|---|---|
| `test [--builtin\|--all] [<file>…]` | Default runs built-ins, trusted project files, and the user file. Untrusted project files are skipped and listed on stderr. `--builtin` is built-ins only. `--all` also runs untrusted project files. Named files are tested as written. Success stdout is exactly `ok`. Exit 0 or 1. |
| `check <file>…` | Parse, compile, and lint. Diagnostics are `file:line:col: error\|warning: message`. Exit 1 when any error is present. |
| `list [--json]` | id, origin (`builtin`, `project`, `user`, `env`), file, match, and stage kinds. Schema 1 lists its strategy name. |
| `which -- <command…>` | The filter `exec` would pick, or `no filter` with exit 1. |
| `run <id> [--exit N] [--command "<text>"]` | Reads raw stdin and writes the filtered body to stdout. Stderr is `bytes a→b, est_tokens a→b, lossless\|lossy` plus the estimate note. |

Lint errors: empty description, bad or oversized regex, unknown stage or key, duplicate test name, a test with no assertion, more than 32 stages or 64 patterns.

Lint warnings (errors when the file is a built-in): `match` does not start with `^`, no tests, no test with a non-zero exit. A non-built-in file that reuses a built-in id warns that it shadows that filter.
