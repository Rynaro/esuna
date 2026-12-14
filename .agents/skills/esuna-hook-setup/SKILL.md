---
name: esuna-hook-setup
description: Change or troubleshoot Esuna init, uninstall, or doctor behavior when host configuration paths, hook installation, settings preservation, or effective readiness are involved.
---

# Esuna Hook Setup

Start with the affected host and scope in the [hook setup table](../../../docs/HOOKS.md#install-with-esuna-init). Use a synthetic project and home, with child-only overrides for `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, and `XDG_CONFIG_HOME` when relevant. Seed an unrelated setting, a foreign hook, and a mode such as `0600`. Exercise user and project scope together if the feature changes precedence.

1. Snapshot the configuration files, backups, modes, and symlink targets. Dry-run must leave the snapshot intact. Install twice and check one managed entry, unchanged unrelated values, and an original backup. For malformed or symlink targets, duplicate decoded keys, and the reserved `$serde_json::private::RawValue` key at any depth, check preflight across every selected file and confirm no target or backup was written. Writes are atomic per file, so test a runtime write error separately from preflight.
2. Compare exact values immediately after install. Use an independent JSON reader with arbitrary precision for values such as `90071992547409931234567` and `1.00000000000000001`. Formatting may change, so compare parsed values and exact number spellings. Verify clean uninstall restores the original bytes from a compatible backup and preserves the target's mode. In a separate case, add an unrelated edit without reserializing the precision fixtures, then verify uninstall keeps it and removes only the managed entry.
3. For `doctor`, check `--check` and `--check --json` with an effective enabled control and an installed but disabled case. For Claude, test `disableAllHooks` at the affected scopes as well as conflicting values. Check the machine-readable reason, readiness, exit code, unchanged snapshot, and absence of synthetic private values in reports. Use the applicable host precedence and report any unmodeled scope.

`doctor` inspects on-disk configuration. To verify live activation, check that the host can find the intended `esuna` binary on its own `PATH` and observe a harmless hook invocation in an isolated host session.

```sh
cargo test --locked --test init
python3 -B .agents/skills/esuna-hook-setup/scripts/probe_claude_setup.py /path/to/esuna
```

The script isolates a Claude project and checks precision through installation and uninstall with a foreign edit, plus enabled and disabled `doctor` controls. It tests only the binary path you pass and cannot distinguish builds by version. The original 0.15.0 baseline exits 1 because it rounds the numbers and reports the disabled hook ready. Record the source commit when comparing it with a candidate that may report the same version. The precision checks cover [#19](https://github.com/Rynaro/esuna/issues/19). Disabled-hook readiness is the separate [#22](https://github.com/Rynaro/esuna/issues/22). Turn any newly required transition into a regression in [init.rs](../../../tests/init.rs).
