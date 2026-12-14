# Hooks

Esuna's host hooks rewrite the pending shell command so a matched segment runs as `esuna <tool>`. They do not widen permissions: a rewrite never grants an approval the host would not already give, and a command the host or the user denied is left untouched (the hook exits 0 and prints nothing).

The hook path does not create files, directories, or a database. On bad input, an unreadable policy file, or a missing binary, it exits 0 with empty stdout. `ESUNA_HOOK_DEBUG=1` prints one JSON object on stderr (`agent`, `verdict`, `reason`, `emitted`). The default is off.

## Install with `esuna init`

`esuna init [--agent claude|cursor|codex|opencode|all] [--global|--project] [--dry-run] [--uninstall] [--yes]` installs one fail-open hook. The default is `all` and `--project`. Esuna recognizes its exact managed hook command, either `esuna hook <agent>` or the installed `sh -c` wrapper. Claude Code and Codex use the `PreToolUse` event with a `Bash` matcher and a nested command hook. Cursor uses `preToolUse` with the `Shell` matcher. Unrelated entries are preserved.

`init` validates and plans all selected targets before the first write. It refuses duplicate object keys after JSON string unescaping and the reserved `$serde_json::private::RawValue` key at any depth. These checks happen before any selected target or backup is written. Unrelated values, including exact numeric spellings, are preserved. Successful edits may change JSON formatting.

Writes are atomic per file. The first write backs up prior bytes to `<file>.esuna.bak` without replacing an existing backup. There is no transaction across multiple files, so a write failure can leave earlier files changed. `--dry-run` prints a unified diff and writes nothing. Review its contents before sharing because personal settings can appear in the diff. Setup refuses symbolic-link targets. The OpenCode plugin is changed only when it matches Esuna's managed content. A custom plugin is preserved. `--uninstall` removes only the exact Esuna hook. See the [compatibility guide](COMPATIBILITY.md#hook-setup-safety).

The shell command esuna installs is:

```text
sh -c 'command -v esuna >/dev/null 2>&1 || exit 0; exec esuna hook <agent>'
```

That exits 0 with empty stdout when `esuna` is not on `PATH`.

Docs accessed 2026-12-12:

| Host | Project | Global | Shape |
| --- | --- | --- | --- |
| Claude Code | `.claude/settings.json` | `~/.claude/settings.json` | `hooks.PreToolUse[]` group `{matcher:"Bash", hooks:[{type:"command", command}]}` |
| Cursor | `.cursor/hooks.json` | `~/.cursor/hooks.json` | `{"version":1,"hooks":{"preToolUse":[{"command","matcher":"Shell"}]}}` |
| Codex | `.codex/hooks.json` | `~/.codex/hooks.json` | same `PreToolUse` / `Bash` / `{type,command}` shape as Claude Code |
| OpenCode | `.opencode/plugins/esuna.ts` | `~/.config/opencode/plugins/esuna.ts` | the plugin source `hooks/opencode/esuna.ts` |

- Claude Code: [Hooks reference](https://code.claude.com/docs/en/hooks), [Settings](https://code.claude.com/docs/en/settings)
- Cursor: [Hooks](https://cursor.com/docs/hooks)
- Codex: [Hooks](https://learn.chatgpt.com/docs/hooks)
- OpenCode: [Plugins](https://opencode.ai/docs/plugins/), [Migrate plugins from V1](https://opencode.ai/docs/build/plugins/migrate-v1/)

Claude Code, Cursor, and Codex match that table. Two host-doc details change the global path when an environment variable is set, and OpenCode's directory name does not match the singular `plugin` path:

- Claude Code stores user settings in `CLAUDE_CONFIG_DIR` when that variable is set ([Settings](https://code.claude.com/docs/en/settings), accessed 2026-12-12). `esuna init --global --agent claude` writes `$CLAUDE_CONFIG_DIR/settings.json` in that case, and `~/.claude/settings.json` otherwise.
- Codex reads user hooks from `$CODEX_HOME/hooks.json` when `CODEX_HOME` is set, and `~/.codex/hooks.json` otherwise ([Hooks](https://learn.chatgpt.com/docs/hooks), accessed 2026-12-12). `esuna init --global --agent codex` follows that.
- OpenCode discovers direct `.ts` files in `.opencode/plugins/` and `~/.config/opencode/plugins/` ([Plugins](https://opencode.ai/docs/plugins/), accessed 2026-12-12). The v1 migration page says v2 still loads the singular `plugin` directory and that new files belong in `plugins` ([Migrate plugins from V1](https://opencode.ai/docs/build/plugins/migrate-v1/), accessed 2026-12-12). This installer writes `plugins`.

Cursor's project and user files are `.cursor/hooks.json` and `~/.cursor/hooks.json`, schema version 1, event `preToolUse`, with `command` and `matcher` on each entry ([Hooks](https://cursor.com/docs/hooks), accessed 2026-12-12). That is the shape already used in this repo.

`ESUNA_BIN`, when set and executable, is the binary the shell scripts and the OpenCode plugin run. Otherwise they use `esuna` on `PATH`.

## Claude Code

Docs, accessed 2026-12-11:

- [Hooks reference](https://code.claude.com/docs/en/hooks) — `PreToolUse` output
- [Permissions](https://code.claude.com/docs/en/permissions) — `permissions.deny` / `permissions.ask` and Bash patterns
- [Settings](https://code.claude.com/docs/en/settings) — file locations

Response: `hookSpecificOutput.updatedInput` for `PreToolUse`, with no `permissionDecision`. `updatedInput` replaces the tool input, so every other `tool_input` field (for example `description`) is copied and only `command` changes.

The hooks reference says `updatedInput` can be combined with `permissionDecision: "allow"` to auto-approve, and that **with no `permissionDecision`, auto mode can deny the changed call** because the server reviewed the original input. Esuna still omits `permissionDecision`. Emitting `allow` would approve the rewritten command. The trade-off is that an auto-mode session may refuse the rewritten call; the original command is what the host already reviewed.

Deny and ask rules are read from, in order:

1. `<cwd>/.claude/settings.local.json`
2. `<cwd>/.claude/settings.json`
3. `<home>/.claude/settings.json`

Only `permissions.deny` and `permissions.ask` arrays of strings are used. A deny entry matching any segment wins over ask. `permissions.allow` is not turned into a hook verdict.

Documented Bash shapes that this hook matches:

- `Bash` and `Bash(*)` match every command
- `Bash(<exact>)` matches that command text only
- `*` is a wildcard. A trailing ` *` whose pattern has no other `*` also matches the bare prefix: `Bash(git push *)` matches `git push` and `git push origin`
- A trailing `:*` with no other `*` is the same prefix form: `Bash(git push:*)` matches the same commands as `Bash(git push *)`. `:*` is only special at the end of the pattern
- Anything else is a glob (`Bash(ls*)` matches `lsof`)

Rules are applied to the original command, per segment from the quote-aware `&&` / `||` / `;` splitter, and per side of a `|`. Leading `VAR=value` assignments are stripped before the match. Any denied segment means the hook prints nothing, so a deny rule for `git push` cannot be skipped by rewriting that segment to `esuna git push`.

Paste `hooks/claude/settings.snippet.json` into the project's `.claude/settings.json` (do not commit a repo-root settings file for this). The command path uses `${CLAUDE_PROJECT_DIR}`.

## Cursor

Docs, accessed 2026-12-11:

- [Hooks](https://cursor.com/docs/hooks) — `preToolUse` output schema

The output table lists `permission` as a string (`"allow"` to proceed, `"deny"` to block). `updated_input` is marked optional. `user_message` and `agent_message` are optional. `permission` is not. The same page says that for permission hooks, including `preToolUse`, exit 0 with JSON that does not match the schema **blocks** the action. The page does not say `updated_input` is applied when `permission` is omitted.

`"ask"` is accepted by the schema and is not enforced for `preToolUse` today, so it does not force a prompt and it does not grant allow.

Esuna therefore emits:

```json
{"continue": true, "permission": "ask", "updated_input": {"command": "…"}}
```

`updated_input` is the original tool input with only `command` replaced. The value is never `"allow"`.

Trade-off, instead of omitting `permission`: omitting it is not documented, and a schema mismatch fails closed (the tool call is blocked). `"ask"` keeps the rewrite eligible without widening to allow. It also does not reliably raise an approval card.

Cursor's hooks reference does not document a command deny file. Release notes mention `~/.cursor/permissions.json` `terminalAllowlist` as an allowlist ([release notes](https://cursor.com/docs/release-notes), accessed 2026-12-11) and do not specify a deny grammar there. This hook does not read that file. The Cursor verdict is `unknown`, and the response stays `ask`.

## Codex

Docs, accessed 2026-12-11:

- [Hooks](https://learn.chatgpt.com/docs/hooks) — `PreToolUse` / `updatedInput`
- [Rules](https://learn.chatgpt.com/docs/agent-configuration/rules) — `prefix_rule` files

The hooks page says: return `updatedInput` only with `permissionDecision: "allow"`; other `updatedInput` shapes are reported as errors. That pair is how a rewrite is applied, and the same contract treats the decision as allowing the rewritten call.

Esuna emits `allow` only when all of these hold:

1. Every wrapped segment is on the read-only list `hostrules::AUTO_ALLOW` (a const, not user-extensible): `git status|diff|log|show`, `rg`, `grep`, `cargo test|build|check|clippy` (optional `+toolchain`), `go test|build`, `pytest`, `python -m pytest`, `python3 -m pytest`, `vitest`, `node --test`, `ruff|eslint|golangci-lint|tsc|mypy` with no `--fix`, `-w`, or `--write`, and `npm|pnpm|yarn test`. `cargo clippy --fix` is not on the list. `grep -w` / `rg -w` stay allowed (`-w` is word match there).
2. No host deny or ask rule matches the original command.
3. `ESUNA_CODEX_AUTO_ALLOW` is not `0`.

Otherwise Codex prints nothing. The whole tool call is what `allow` would approve, so a mutating segment blocks the allow even when that segment is not wrapped. Mutating commands are `git push`, `git commit`, `git add`, any `docker`, `kubectl`, or `terraform` invocation, and installs (`npm`/`pnpm`/`yarn` `install|i|ci|add`, `pip`/`pip3`/`brew`/`apt`/`apt-get install`, `cargo install`, `go install`).

The allow reason is exactly: `esuna rewrite of a read-only command; host approval still applies`.

Plan versus the docs: the reason text says host approval still applies, while the Codex hook contract uses `permissionDecision: "allow"` as the approval that makes `updatedInput` run. Esuna does not pretend the host ignores that allow. The reason is the operator-facing note, and `ESUNA_CODEX_AUTO_ALLOW=0` is how to refuse the protocol allow entirely (no rewrite).

Codex command rules are read from `<cwd>/.codex/rules/*.rules` and `<home>/.codex/rules/*.rules`. A `prefix_rule` matches an argv prefix. `decision` is `forbidden` (deny), `prompt` (ask), or `allow` (default when omitted). The strictest match wins (`forbidden` over `prompt` over `allow`). The parser accepts the documented call shape, including a union at one argument position (`["diff", "show"]`), comments, and extra fields such as `justification`. A file that calls `load(` is not executed; the hook prints nothing for that call. Project rules are read even when the Codex project trust bit is unknown, which can only add a deny or ask, not an allow Esuna would not already require from `AUTO_ALLOW`.

## OpenCode

The plugin (`hooks/opencode/esuna.ts`, id `esuna`) rewrites `bash` and `shell` commands in `tool.execute.before` by setting `output.args.command` from `esuna hook opencode -- <command>`. The CLI response is `{"command": "…"}`. `ESUNA_DISABLED === "1"` skips the rewrite. The helper timeout is 2 seconds. A missing binary or a non-JSON reply leaves the command unchanged.

`ESUNA_BIN` is used when it is set and executable (`X_OK`); otherwise the plugin runs `esuna` on `PATH`. There is no documented OpenCode deny file for this hook, so the verdict is `unknown` and a rewrite does not carry a permission field.

## Manual checklist

Run these on a real host after installing the hook. The automated tests do not replace them.

1. **Claude.** Paste `hooks/claude/settings.snippet.json` into `.claude/settings.json`. Ask for `cargo test`. The command that runs should start with `esuna cargo test`, and the UI should not show a hook allow. Add `"Bash(git push:*)"` under `permissions.deny`, ask for `git push && cargo test`, and confirm the hook does not rewrite it (the original command remains).
2. **Cursor.** With `.cursor/hooks.json` pointing at `hooks/cursor/esuna-rewrite.sh`, ask for `git status`. The hook log should show `permission: "ask"` and `updated_input.command` starting with `esuna git status`, and it should not show `"allow"`. Confirm whether the product still prompts; `ask` is not enforced on `preToolUse` as of the doc date above.
3. **Codex.** Ask for `git diff`. The hook should return `permissionDecision: "allow"` and the reason string above, and the command should be wrapped. Ask for `git push`, `docker run`, and `terraform apply` and confirm the hook prints nothing. Set `ESUNA_CODEX_AUTO_ALLOW=0` and confirm `cargo test` is also left untouched. Add a `prefix_rule` with `decision = "forbidden"` for `git status` and confirm that command is not rewritten.
4. **OpenCode.** Point `ESUNA_BIN` at an executable esuna and run a `bash` tool command such as `rg pattern src`. The command should be wrapped. Unset `ESUNA_BIN` and remove esuna from `PATH`; the original command should run. Set `ESUNA_DISABLED=1` and confirm the command is not wrapped.
