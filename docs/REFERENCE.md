# CLI and behavior reference

This page covers details for people configuring Esuna, reviewing its data handling, or troubleshooting a command. For first-time setup, start with the [README](../README.md). For host-specific configuration see [hook setup](HOOKS.md), and for filter authoring see the [filter guide](FILTERS.md).

## Commands

| Command | Use |
|---|---|
| `esuna <tool> [args...]` | Run the real tool and present filtered stdout. If either captured stream contains invalid UTF-8 or NUL, both streams pass through unchanged and are not stored |
| `esuna --focus LITERAL [--focus LITERAL ...] -- rg -n [args...]` | Prioritize numbered payload rows containing any known literal while preserving the original search. Also supports `grep` |
| `esuna rewrite -- <command>` | Print a rewritten command for a host to execute |
| `esuna --then '<shaper>' [--] <tool> [args...]` | Run a tool, then apply `head`, `tail`, or `grep` to stdout. The shaper still runs when output filtering is disabled or unsafe |
| `esuna recall <hash\|prefix\|path>` | Read archived output. Supports `--list [--json]`, `--prune`, `--lines A:B`, `--head N`, `--tail N`, `--grep RE`, and bounded, repeatable `--fixed-strings LITERAL` with opt-in `--page` or `--page-session` pagination |
| `esuna query <hash\|prefix> <terms...>` | Search an available overflow index. Supports `--limit`, `--context`, `--max-bytes`, `--regex`, `--fts`, and `--json` |
| `esuna trust [--path dir] [--yes]` | Approve project-local filters |
| `esuna trust --status [--json]` | Check whether project-local filters are trusted |
| `esuna untrust [--path dir]` | Forget approval for project filters |
| `esuna hook <agent>` | Run a host hook. Agents are `claude`, `cursor`, `codex`, or `opencode` |
| `esuna filters <test\|check\|list\|which\|run>` | Inspect and exercise filters. `esuna filter` is an alias |
| `esuna eval <session.json>` | Replay one evaluation session |
| `esuna eval --suite <dir> --runs <dir> --pricing <file>` | Replay scenarios and compare recorded runs |
| `esuna init [--agent <host\|all>]` | Install or remove hooks. Supports `--project`, `--global`, `--dry-run`, `--uninstall`, and `--yes` |
| `esuna gain [--since 7d]` | Summarize local runs and estimates. Supports `--by filter\|command\|project` and `--json` |
| `esuna discover` | Find commands in Claude Code and Codex session logs that no loaded filter matches |
| `esuna records [FILE\|-]` | Filter JSON or JSONL into a byte-bounded `esuna.records.v1` response. Supports `--archive`, `--format`, `--at`, `--where`, `--select`, `--max-bytes`, and `--offset` |
| `esuna diagnostics --format cargo\|ruff\|eslint [FILE\|-]` | Normalize compiler or linter JSON into a byte-bounded `esuna.diagnostics.v1` response. Supports `--archive`, `--max-bytes`, and `--offset` |
| `esuna learn <class>` | Write an untrusted schema 2 filter draft under `.esuna/filters/` |
| `esuna history clear` | Delete history rows. `prune --older-than 90d` removes older rows |
| `esuna calibrate [--since 30d]` | Review recall statistics. `--apply` writes calibration, and `--reset` removes it |
| `esuna doctor` | Inspect the binary, hooks, filter trust, database, recall directory, and calibration |
| `esuna --help`, `esuna --version` | Show help or version |

For full filter commands and schema, see [filters](FILTERS.md#esuna-filters) and [schema 2](FILTERS.md#schema-2). OpenCode can also pass an explicit command as `esuna hook opencode -- rg pattern src`.

`records` and `diagnostics` are explicit Esuna commands. Binaries older than 0.15.0 treated an unrecognized first word as a tool command, so upgrade before using these names in scripts. Their schemas, limits, and exit status are described in the [0.15 guide](COMPATIBILITY.md).

### Rewrite previews and shell expressions

Quote the full expression when previewing shell operators. Otherwise the shell can interpret them before Esuna receives the command.

```sh
esuna rewrite -- 'cargo test && git status'
```

This prints `esuna cargo test && esuna git status` and exits **3** to indicate that a rewrite was produced. It prints a command and does not execute it. A rewrite that is left untouched exits **1**.

Esuna leaves a command untouched when it would alter behavior, including a command with `ESUNA_DISABLED=1`, unsupported pipe consumers such as `wc`, or follow and watch flags (`-f`, `--follow`, `-w`, `--watch`). Those flags are checked as words, so `docker build -f`, `git diff -w`, and `rg -w` also stay unwrapped. Automatic pipeline rewriting requires a single supported `tail` or `grep` shaper and a matching tool. `grep` is wrapped only when that filter cannot drop lines. A segment followed by `&&` or `||` stays untouched when wrapping it could change failure control flow. `PIPESTATUS` or an earlier `set -o pipefail` leaves the whole command untouched.

Automatic rewriting leaves `head` and `grep -m` pipelines to the shell. These consumers can finish while the producer is still writing. An explicit `esuna --then` command still accepts supported `head`, `tail`, and `grep` options and collects the producer's complete output before starting the shaper.

Set `ESUNA_DISABLED=1` in Esuna's environment to run a direct `esuna <tool>` invocation without filtering, history, or archiving. The original stdout, stderr, and child status pass through. Direct CLI execution also accepts `ESUNA_DISABLED=true`. The value `1` disables command rewriting and hooks. An inline assignment such as `ESUNA_DISABLED=1 cargo test` is left unwrapped by `esuna rewrite`. With `--then`, the selected shaper still processes the original stdout and the configured pipeline status rule still applies.

An environment prefix on a command can still be rewritten with this command.

```sh
esuna rewrite -- 'env FOO=1 cargo test'
```

This prints `env FOO=1 esuna cargo test`.

### Exit codes

| Code | Meaning |
|---|---|
| **0** | Help or version, successful hook, passing `filters test`, an `eval` result that is ok, not recorded, or inconclusive, or completed literal recall |
| **1** | `rewrite` left the command untouched, a capped query could not fit a matching result, filter tests failed, evaluation found a fidelity violation, dispatch error, project filter is untrusted, or literal recall found no hit (silently) or rejected invalid input (with a diagnostic) |
| **2** | Required command is missing, the `--then` shaper is unsupported, or evaluation found a configured regression |
| **3** | `rewrite` produced a rewritten command, literal recall omitted a matching line because it exceeded the byte cap, or a paginated recall page has a continuation cursor |
| **127** | Child process could not be spawned |
| **Tool status** | Successful execute or passthrough returns the child tool's exit status |
| **128 + signal** | Unix signal exit |

`records` and `diagnostics` use **0** for a complete response, **3** for a valid page with more rows, and **1** for invalid input or command errors. Exit 3 may produce no stdout when even the response envelope does not fit. `doctor --check` exits **1** if any selected host is unready. One matching configuration scope is enough unless either scope is invalid or unreadable. These statuses describe Esuna's parser or configuration check, not the producer tool. Preserve and check producer status independently. See [compatibility](COMPATIBILITY.md#stable-exit-behavior).

`eval` suite regressions exit 2 when `--fail-on-regression` is used. A missing command exits 2, while a child spawn failure exits 127. `trust` without `--yes` also exits 1 when run without a terminal. `trust --status` exits 1 when a project filter is untrusted.

## Output, recall, and privacy

Esuna filters stdout. It does not rewrite conversation history or transcripts. The displayed result depends on the command output and local history state. With the same raw bytes and same local state, it produces the same display. Later runs do not change output that was already shown in an earlier turn.

Filtering aims to reduce repetitive success noise while retaining useful diagnostics. If a failing command's filtered output would omit the failure body, Esuna falls back to the original. Esuna also shows the original when the shortened body plus its recall pointer would cost more by the token estimate than the original output. Estimates use `ceil(bytes / 4)`, not a provider bill. See [built-in search listings](FILTERS.md#built-in-search-listings) for the additional savings thresholds.

When Esuna stores a shortened result, it writes an archive and appends a pointer to the command output. The pointer includes the archive location, original byte and line counts, and the exit status. It can include a `query:` command when an overflow index is available. The query hint may be omitted when including it would make the pointer too long, even when an index exists. With `--then` pipe shapers, the pointer goes to stderr so the shaper cannot remove it.

The default archive directory is `$HOME/.local/share/esuna/recall`, or `.esuna/recall` when `HOME` is unset. Set `ESUNA_RECALL_DIR` to choose another location. The default limits are 256 MiB total, 32 MiB uncompressed per entry, and 14 days. Esuna compresses archives by default, redacts common secret formats on a best-effort basis, and prunes expired then oldest entries when needed to stay within the size cap. Redaction applies only to stored archives. A recovered redacted archive can differ from the original command output. Set `ESUNA_RECALL_REDACT=0` to store without redaction.

Large archives and output with omitted lines can be searched with `esuna query`. Esuna indexes a redacted archive when the original or archive is at least 12,288 bytes, or when the displayed output omitted lines. Indexing is best-effort. If the database is unavailable, the command status remains unchanged and the archive can still be read with `esuna recall`. Search terms are quoted by default for FTS. `--fts` passes raw FTS5 syntax, and `--regex` searches chunks with a regular expression. Query defaults are 5 results, 2 context lines, and 4,000 output bytes. The byte cap includes the complete rendered response. When a hit needs a shorter preview, Esuna keeps whole matching lines before optional context and reports their line range. If no complete matching line fits, the command exits 1 and writes a bounded recovery hint to stderr when space permits. Very small caps can leave no room for that hint. Successful JSON output remains valid, including empty results and `--limit 0`, when the result fits the cap.

With one `--fixed-strings` literal, recall matches case-sensitively, treats punctuation literally, returns complete matching lines, and continues to later matches if an earlier line does not fit. With several literals, repeat the flag to scan the archive once and select the union of matching physical lines. Each line keeps its original bytes and position, even when it matches more than one literal.

The default 4,000-byte output cap includes the omission hint. For a multi-literal lookup, Esuna gives each new literal a first whole-line representative when it fits alongside earlier representatives. A later hit for a new literal can replace extra hits for a literal already shown. Selection is best-effort. If representative lines cannot all fit together, some keys may remain uncovered. A row skipped before a later representative opens space is not reconsidered. Any omitted matching line returns exit 3, including when no line fits. The cap limits displayed output, while the archive is still loaded for lookup. Literal recall works without an overflow index. `--grep` accepts a regular expression and exits successfully when there are no hits.

The examples use an illustrative hash prefix. Replace it with your own hash prefix for `esuna query` or `esuna recall`. The `esuna recall` command also accepts the path printed after `raw:` in your command output.

```sh
esuna recall 3041fb06
esuna query 3041fb06 compiler error
esuna recall 3041fb06 --lines 20:40
esuna recall 3041fb06 --fixed-strings 'request.id=7821' --max-bytes 4096
esuna recall 3041fb06 --fixed-strings 'request.id=7821' --fixed-strings 'request.id=9934'
```

The `runs` table stores command class, filter id, exit status, elapsed time, byte and token estimates, lossy status, recall hash, a working-directory hash, optional session id, and a hash of shown text. It does not store command arguments, paths, or output in those rows. `last_run` stores a short output tail and hashes of session, project, command, and raw output. SQLite can also hold indexed chunks from redacted archives. `ESUNA_HISTORY=0` disables the database. `ESUNA_DATA_DIR` selects the data directory, which defaults to `~/.local/share/esuna`. The database file is `esuna.db`. A corrupt or unreadable database does not change the command's exit status, though indexing is skipped.

`esuna hook` and `esuna rewrite` do not open the database.

### Ordered literal recall pages

Add `--page` to the first request. On each continuation, replace `--page` with `--cursor TOKEN` from stderr and keep the same archive and literal set. Pages return complete matching physical rows in archive order, preserving duplicate-valued lines and original line endings. Esuna rereads and validates the archive on every page. A changed decoded archive or literal set makes the cursor stale. The cursor line, including `--cursor` and its newline, is 38 bytes normally or 44 bytes for decoded archives of at least 4 GiB. History records each page that delivers rows when history is enabled.

```sh
esuna recall 3041fb06 --fixed-strings 'request.id=7821' --fixed-strings 'request.id=9934' --page
# Continue with the --cursor TOKEN pair printed on stderr
esuna recall 3041fb06 --fixed-strings 'request.id=7821' --fixed-strings 'request.id=9934' --cursor TOKEN
```

Exit 3 with a cursor means more rows remain. Exit 0 means the archive is exhausted. If the next row and cursor cannot fit, Esuna prints no rows and provides a sufficient `--max-bytes N` hint only when it fits. Retry the same page with that larger cap. The cap covers stdout and stderr together. Exit 1 with no output means no matches. See the [local page comparison](../evals/OUTCOMES.md#paginated-archive-recovery).

### Persistent page session

Use `--page-session` with repeatable `--fixed-strings` to keep one decoded, validated archive snapshot in memory while requesting pages. Esuna prints the first page immediately. After a partial page it writes the usual `--cursor TOKEN` line to stderr and waits for one newline on stdin. Press Enter to request exactly one more page. LF or CRLF works. EOF ends the session with exit 3. Replace `--page-session` with `--cursor TOKEN` from stderr to resume in a separate process against the current archive. A blocked first page exits 3 without advancing. Retry with a larger `--max-bytes N` and the same `--page-session` flag, or use the preceding cursor after a later page is blocked. Invalid input exits 1. History records each page that delivers rows when enabled.

Changes to or removal of the archive while the session waits do not affect its in-memory snapshot. A later `--cursor` command rereads and validates current decoded content. If the initial request finds no matches, Esuna exits 1 silently. The byte cap applies to each emitted page, including its cursor line. For exact byte capture over pipes, drain stdout and stderr concurrently, then send one newline only after receiving the cursor. A terminal may echo input or translate newlines.

```sh
esuna recall 3041fb06 --fixed-strings 'request.id=7821' --fixed-strings 'request.id=9934' --page-session --max-bytes 4000
```

Exit 0 means the session exhausted matching rows. The existing `--page` and `--cursor` flow remains useful for hosts that start a separate process per response. See the [local page-session results](../evals/OUTCOMES.md#persistent-page-session).

## Optional Jest assertion preview

Set `ESUNA_JEST_ASSERTIONS=1` to enable the assertion preview for a direct failing Jest command with exit code 1 that matches Esuna's registered built-in Jest filter. The option recognizes Jest's default failure reporter. A preview keeps the test title, matching source frame, and literal changed values in supported flat object diffs. Nested or otherwise complex assertions are retained as whole assertion blocks when their contents and budget permit. The default preview body limit is 36 lines and 4,000 bytes before any raw-output pointer is added. Calibration can adjust the line budget. If a recognized complete block exceeds the budget, Esuna shows the full original output.

Unrecognized reporter shapes, incomplete or ambiguous blocks, JSON mode, pipelines, and custom filters use the existing path. The opt-in does not invent or summarize values. Turn it off by unsetting the variable.

## Optional live Cargo stderr

Set `ESUNA_CARGO_LIVE_STDERR=1` for direct built-in `cargo test` commands, including `cargo +toolchain test`. Esuna forwards stderr as the child writes it. Safe stdout can still use the built-in Cargo filter while it stays within a 1 MiB capture bound.

If stdout exceeds the bound, or stdout or stderr contains invalid UTF-8 or NUL, Esuna passes through the original streams and skips history and archive storage. When compaction is active, the recall archive contains stdout only. Live stderr is not archived, and may appear ahead of earlier stdout. If a parent process captures both streams, it should drain them concurrently.

The option applies only to direct matching built-in Cargo test execution. Pipelines, custom filters, other Cargo commands, and disabled execution retain their usual behavior. Unset the variable to restore buffered execution. `ESUNA_DISABLED=1` remains the direct bypass for filtering and storage.

## Optional numbered search preview

Set `ESUNA_SEARCH_RUNS=1` for the predictable-run preview or `ESUNA_SEARCH_RUNS=sample` for irregular numbered listings. Both apply to direct successful `rg -n` or `grep -n` commands handled by Esuna’s built-in search filter with empty stderr. They require a numbered listing beyond the active line budget (200 rows by default). Mode `1` folds runs of at least 12 matches when paths, literal text, and numeric steps stay consistent.

Mode `sample` first tries mode `1`. Its fallback profiles each contiguous named file group separately. At least 90% of rows within a profiled group must share a shape before stable fields can be compared. It keeps each file’s first and last rows, complete groups shorter than 12 rows, diagnostics, and detected exceptions. A heterogeneous group stays complete when it fits the shared budget. Sampling needs a short group among larger results or a detected exception. It rejects ambiguous layouts, a repeated file group, repeated or decreasing line numbers within a file, and required rows that exceed the budget. Omitted ranges are marked explicitly. Fields that vary across most rows can still be missed. The body is capped at 3 KiB and the complete preview with recall pointer at 4 KiB. All omitted lines remain in one raw archive. If the format is unsupported, archive storage fails, or the preview does not fit, Esuna uses the existing output path.

Repeat `--focus LITERAL` to prioritize several known case-sensitive substrings in one search. Esuna runs the original `rg` or `grep` command once and matches each numbered row's payload, excluding the filename and line number. Any supplied literal can select a row. Overlapping or repeated literals display a row once, while distinct rows retain the child output order. Missing literals do not block other matches.

The focused preview keeps every matching row, file endpoints, and protected diagnostics in the original order. A successful focused preview uses `… [N lines omitted from focused preview]` markers and archives the full broad result. Focused commands record run statistics but skip repeat summaries.

Focus applies to supported direct numbered searches when the output exceeds the active line budget or 4,096 bytes. Its body is capped at 3 KiB, and the archive pointer fits within 4 KiB total. It requires an unambiguous numbered format and rows within the active line-length limit. Empty or control-character literals are rejected. The feature keeps the child command and exit status. Without a payload hit, or when parsing, archive storage, savings, or the combined preview budget prevents all required rows from fitting, Esuna uses its established preview without a focused marker. It does not guarantee a match for unsupported or overlong rows.

Use a scoped search when only a known key is needed. Focus preserves the evidence from the broader search and the full result in its archive.

Try the modes on repetitive and irregular listings.

```sh
ESUNA_SEARCH_RUNS=1 esuna rg -n pattern src
ESUNA_SEARCH_RUNS=sample esuna rg -n pattern build.log
ESUNA_SEARCH_RUNS=sample esuna rg -n pattern logs/*.log
esuna --focus 'id=12345' --focus 'id=67890' -- rg -n session logs/
```

Both modes skip pipelines, custom filters, failed commands, stderr-producing commands, and unnumbered output. Esuna skips them when nonempty `RIPGREP_CONFIG_PATH` or `GREP_OPTIONS` could change output. Filename-hidden results are supported only when the command searches one explicit file or standard input. Omitted rows remain available in the raw archive. Use `esuna recall <path> --grep 'regular-expression'` for a regex or `esuna recall <path> --fixed-strings 'literal key'` for a known literal. A scoped native search such as `rg -n -F 'literal key' file` may return the exact record more directly.

## Repeat summaries, history, and calibration

Some filters can collapse a repeated run. This requires the filter's repeat-collapse option, a prior run with the same session (or time window), project, and normalized command within the configured window, matching exit status and raw bytes, and stdout that is not a terminal. The default window is 20 minutes. A summary can replace the shown body only when it costs no more estimated tokens than either the raw output or the output that would ordinarily have been shown. Shaper pipes are not collapsed.

```text
esuna: identical to the previous run of this command (exit=101, 12 lines, raw=0123abcd); showing the last 5 lines
```

The summary tail is the last five lines of the previously shown body. `raw=` is a prefix of the pre-redaction raw output hash. That prefix can be passed to `esuna recall` only when an archive for it exists. Set `ESUNA_COLLAPSE=0` to turn off replacement. User configuration can set `[collapse] mode` to `tail` (default), `marker`, or `off`. A missing or locked database, or `ESUNA_HISTORY=0`, disables collapse without changing the tool's exit status. `ESUNA_SESSION` supplies the sanitized session id. Hooks add one only when the host payload includes it.

`esuna gain` reports run counts, estimated tokens, and recall rate, with recalls shown alongside lossy runs. `esuna calibrate` calculates lossy runs, recalls matched by hash, recall rate, and median estimate per filter over the selected period. It is a dry run by default. `--apply` writes user-level `~/.config/esuna/calibration.toml` and can only loosen filters. Level 1 doubles head, tail, and line caps. Level 2 keeps ANSI stripping and drops nothing else. Calibration does not tighten filters or edit project filter files. `--reset` removes the calibration file.

## Configuration

Environment variables override settings in user configuration.

| Variable or path | Purpose |
|---|---|
| `ESUNA_DISABLED=1` | Direct Esuna execution passes through original output and status without filtering, history, or archive writes. Disables command rewriting and hooks. Direct CLI execution also accepts `true`. |
| `ESUNA_JEST_ASSERTIONS=1` | Opt in to complete assertion previews for supported direct built-in Jest failures |
| `ESUNA_CARGO_LIVE_STDERR=1` | Opt in to live stderr for direct built-in `cargo test` |
| `ESUNA_SEARCH_RUNS=1` | Opt in to compact predictable runs in supported numbered search output |
| `ESUNA_SEARCH_RUNS=sample` | Opt in to a bounded sample for supported irregular numbered listings across files |
| `ESUNA_RECALL_DIR` | Choose the recall archive directory |
| `ESUNA_RECALL_MAX_BYTES` | Total archive limit, default 256 MiB |
| `ESUNA_RECALL_MAX_ENTRY_BYTES` | Maximum uncompressed entry, default 32 MiB |
| `ESUNA_RECALL_TTL_DAYS` | Archive retention, default 14 days |
| `ESUNA_RECALL_COMPRESS` | `1` (default) stores gzip, and `0` stores plain bytes |
| `ESUNA_RECALL_REDACT` | `1` (default) redacts common secret formats in archives, and `0` disables it |
| `ESUNA_HISTORY=0` | Disable the local history database |
| `ESUNA_DATA_DIR` | Choose the data directory containing `esuna.db` |
| `ESUNA_FILTERS` | Add or override user-controlled filter TOML without project trust prompts |
| `ESUNA_NO_PROJECT_FILTERS=1` | Ignore `.esuna/` filters, even if trusted |
| `ESUNA_TRUST_FILE` | Trust store path, default `$HOME/.config/esuna/trust.json` |
| `ESUNA_CONFIG` | User config path, default `$HOME/.config/esuna/config.toml` |
| `ESUNA_BIN` | Executable path used by hooks when set and executable |
| `ESUNA_PIPE_STATUS` | `propagate` (default) preserves a nonzero tool status, otherwise the shaper status. `shell` uses the shaper status |
| `ESUNA_CODEX_AUTO_ALLOW=0` | Disable the Codex hook's read-only `allow` response |
| `ESUNA_HOOK_DEBUG=1` | Print the hook decision as JSON to stderr |
| `ESUNA_SESSION` | Session id supplied to rewritten commands |
| `ESUNA_COLLAPSE=0` | Disable repeated-output replacement |
| `ESUNA_COLLAPSE_WINDOW_SECS` | Repeat window in seconds, default 1200 |
| `~/.config/esuna/calibration.toml` | User-level loosen flags written by `esuna calibrate --apply` |

User recall and collapse settings live in `[recall]` and `[collapse]` in `ESUNA_CONFIG` or `~/.config/esuna/config.toml`. There is no project-level user config. Invalid config is ignored and defaults are used. `ESUNA_FILTERS` and user filter files are not covered by project filter trust.

Project filters load from `.esuna/filters.toml` and sorted `.esuna/filters/*.toml` under the nearest ancestor project root. They are skipped unless explicitly approved by `esuna trust`. Editing or adding a filter clears its approval. A `.esuna` symlink resolving outside the project root is not trusted. `esuna trust --status` reports each filter as trusted, untrusted (new), or untrusted (modified). `esuna trust` without `--yes` requires a terminal.

## Host behavior

Use `esuna init --dry-run` to review changes before installing hooks. Esuna preserves other entries in the host configuration and backs up the previous file once as `<file>.esuna.bak`. See [hook setup and behavior](HOOKS.md) for host-specific paths and schemas.

- A missing binary or hook error exits successfully with empty output, allowing the original command to proceed.
- `ESUNA_BIN` is used by hook scripts and the OpenCode plugin when it names an executable. Otherwise they use `esuna` from `PATH`.
- Claude Code receives an updated command without a permission decision.
- Cursor uses `permission: "ask"`, never `allow`.
- Codex can return `permissionDecision: "allow"` only for a read-only rewrite when no host deny or ask rule matches. `ESUNA_CODEX_AUTO_ALLOW=0` disables this behavior.
- With `--then` pipe shapers, the recall pointer is written to stderr so the shaper cannot drop it.
- OpenCode's plugin calls `esuna hook opencode -- <command>` before shell execution.

## Evaluation

`esuna eval <session.json>` replays one session fixture. Fidelity violations exit 1. Recorded usage can produce `MoreTurns` or `CacheFracture` and exit 2. Run the suite with all required paths using this command.

```sh
esuna eval --suite evals/scenarios --runs evals/runs --pricing evals/pricing.toml
```

The suite replays scenarios under `evals/scenarios/` and compares recorded runs under `evals/runs/` once each scenario reaches its `min_runs` (5 by default). Below the threshold, the verdict is `not recorded`, not a win.

With sufficient runs, the suite checks for increased turns, cache fracture, cost regression, and a success regression. Cost ranges that overlap are inconclusive. `--fail-on-regression` makes identified regressions exit 2. Fidelity violations remain exit 1. Ok, inconclusive, and not-recorded results exit 0. The suite does not call the network. Replay token figures use `ceil(bytes / 4)`, not a provider bill. Pricing entries are placeholders until accompanied by a source URL and date. See [evaluation instructions](../evals/README.md) for recorded-run setup and [verdict definitions](../evals/README.md#verdicts).

## Related projects

- [Eidolons](https://github.com/Rynaro/eidolons) is the agent team and development infrastructure vendored in this checkout.
- [Magicite](https://github.com/Rynaro/magicite) is a local-first skill registry and router.
- [Crystalium](https://github.com/Rynaro/crystalium) provides persistent memory for MCP agents.
