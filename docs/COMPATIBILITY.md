# Esuna 0.15.0

This guide describes the 0.15.0 CLI. The JSON schema identifiers below describe payload formats independently of the Esuna package version. No 0.15.0 release tag or package has been published yet. Esuna remains unpublished to crates.io.

## Explicit commands

Use `esuna records` and `esuna diagnostics` as standalone commands. They read stdin by default and accept a file path or `--archive REF`. Both names previously fell through to generic tool wrapping before 0.15.0. Upgrade Esuna before relying on either explicit command name in scripts.

Both commands emit JSON envelopes identified as `esuna.records.v1` and `esuna.diagnostics.v1`. These identifiers version the response formats independently of the Esuna package version. Consumers should tolerate additive fields and reject unknown schema identifiers. The commands read the supplied data and do not execute the producer or write history.

## Structured records

```sh
esuna records output.json --at /results \
  --where /status '"failed"' --select /id --select /status
```

JSON arrays yield one record per element. A non-array JSON root yields one record. JSONL reads one JSON value per nonblank physical line. `--at` selects a nested array in JSON mode. Pointers use RFC 6901. Repeated `--where` options are combined with AND. Equality is typed JSON equality, so missing and `null` differ. Repeated `--select` options project fields. Missing fields are omitted and explicit `null` is retained.

The `esuna.records.v1` object contains `schema`, `total`, `matched`, `offset`, `returned`, `omitted`, `next_offset`, optional `required_bytes`, and `rows`. Each row contains its source `index` and either `value` or selected `fields`. JSON array indexes and JSONL record indexes are zero-based. Blank JSONL lines do not count. Page offsets count matching rows, not source indexes. The default page cap is 4,000 serialized bytes. Rows are kept whole. Use the returned `next_offset` as `--offset` on the same input and query. The byte cap can change between pages. Changing the input or query between pages can skip or duplicate rows.

Input is UTF-8 and limited to 32 MiB. Gzip decoding applies to `.gz` files read with `--archive`. JSON nesting is limited to 128 levels. Duplicate decoded object keys on the traversed input are rejected. `--archive` reads the current stored archive, which may differ from the original if secret redaction was applied. Prefer the original producer file or captured stdin when exact source values matter.

## Diagnostics

Capture the producer output. Parse it explicitly with Esuna.

```sh
cargo check --message-format=json >cargo-diagnostics.json
esuna diagnostics --format cargo cargo-diagnostics.json

ruff check --output-format=json . >ruff.json
esuna diagnostics --format ruff ruff.json

eslint --format json . >eslint.json
esuna diagnostics --format eslint eslint.json
```

Supported inputs are Cargo compiler-message JSONL, Ruff JSON, and ESLint JSON. The `esuna.diagnostics.v1` response has a `format`, total input findings, unique normalized findings, page metadata, and whole finding rows with severity, nullable code, message, nullable path/line/column, and repeat count. Exact duplicate findings are grouped. Distinct locations remain distinct. Cargo's `build_success` is included when a `build-finished` event is present. Cargo summaries use the first primary span and omit notes and help text.

The default output cap is 4,000 bytes. Use `--offset N` with the same input and `--format` to continue from `next_offset`. You can change the byte cap between pages. Inputs have the same 32 MiB limit and archive gzip support as records. The Esuna parser's exit status reports parse success or pagination. Check the producer's exit status separately. Piping or redirecting producer output does not transfer that status to Esuna.

## Stable exit behavior

For records and diagnostics, exit **0** means the response is complete, **3** means the response is valid but more rows remain, and **1** means invalid input or a command error. When zero rows fit, the response may include `required_bytes` if the hint fits. If even the response envelope cannot fit, exit 3 may produce no stdout. Keep stdout for the JSON response and stderr for errors. Consumers should tolerate added optional fields, but should reject unknown schema versions.

`esuna doctor --json --check` emits `esuna.doctor.v1`. `--agent claude|cursor|codex|opencode` restricts the check. Exit **0** means every selected host has a recognized Esuna setup in either project or global scope. Exit **1** means at least one is unready. Readiness is configuration-only. It does not verify that a host application is installed, running, or invoking the hook successfully. The report contains executable and configuration paths plus status values. Treat it as local environment data and avoid publishing it unreviewed.

Each scope status is `invalid`, `unreadable`, `installed`, `drifted`, `missing`, or `unavailable`. A host's summary uses that severity order. A missing global home is unavailable. A host is ready when either inspected scope is installed unless an invalid or unreadable scope takes precedence.

## Hook setup safety

Start by previewing the selected configuration changes.

```sh
esuna init --agent codex --dry-run
esuna init --agent codex
esuna doctor --agent codex --json --check
```

`init` validates and plans every selected file before it writes any selected file. It refuses duplicate object keys after JSON string unescaping and the reserved `$serde_json::private::RawValue` key at any depth. Preflight completes before any selected target or backup is written. Unrelated values, including exact numeric spellings, are preserved, though a successful edit may change JSON formatting.

Writes are atomic per file and existing files are backed up once to a sibling `.esuna.bak`. There is no cross-host transaction. A filesystem failure during the write phase can leave earlier files applied, so inspect the dry-run diff and the resulting state after an error. Review dry-run output before sharing it because existing configuration values may be personal.

Setup refuses symbolic-link targets. Invalid or unsupported host configuration is preserved and reported as an error. The OpenCode plugin is only replaced or removed when its content matches Esuna's managed plugin. A different plugin is protected. `--uninstall` removes Esuna's hook.

To roll back after setup, run `esuna init --agent NAME --uninstall` and inspect the resulting configuration. A compatible backup restores the original bytes and preserves the target's mode, including private mode `0600` on Unix. If settings changed after installation, uninstall removes Esuna's managed hook while preserving the current settings instead of restoring a stale backup. Review both files before restoring a backup manually.

## Upgrade and rollback

The 0.15.0 command additions do not migrate the archive or SQLite schema. Existing filters, hooks, archives, and database files remain in their existing locations. Back up local configuration before upgrading if you depend on hand-edited host hooks.

To upgrade, install the candidate binary, verify its version, review `esuna doctor --json`, then preview any hook changes with `esuna init --dry-run`. Apply only the host setup you use. To roll back, reinstall the prior binary and use `init --uninstall` only if you want to remove Esuna's current hook entry. The binary rollback does not reverse edits already made to host configuration. Restore a reviewed backup when necessary.

## Install and verify packages

Use a verified release package for your platform when one is available. Otherwise install from the source checkout with Git and Rust 1.80 or newer.

```sh
git clone https://github.com/Rynaro/esuna.git
cd esuna
cargo install --locked --path .
esuna --version
```

The release workflow builds and tests packages for Linux x86_64 and aarch64, and macOS x86_64 and aarch64. Expected assets use names such as `esuna-v0.15.0-aarch64-apple-darwin.tar.gz` with a sibling `.sha256` checksum file. Verify an asset before extracting it.

```sh
shasum -a 256 -c esuna-v0.15.0-aarch64-apple-darwin.tar.gz.sha256
tar -tzf esuna-v0.15.0-aarch64-apple-darwin.tar.gz
```

The release workflow uploads artifacts only after each extracted binary passes package verification. The tag publisher waits for all four package jobs, checks the tag against the crate version, creates a draft, then publishes it automatically. A matching tag push can publish a release when the workflow succeeds. If an upload or publisher step fails, inspect the workflow run and GitHub draft assets first. Re-run the failed workflow only after confirming which assets exist. Do not overwrite assets manually. Compare the checksum and inspect each archive before replacing a draft asset.
