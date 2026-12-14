---
name: esuna-filter-development
description: Add or tune an Esuna output filter, numbered search preview, or focused search result when compaction must preserve diagnostics, exact matches, and recoverable evidence.
---

# Esuna Filter Development

For a new tool or compact view, capture representative raw stdout, stderr, command, and exit status. Identify what the caller needs to act, such as an exact failing diagnostic or a path, line number, and payload. Select a narrowly anchored matcher and reuse the TOML stages when they express the transformation. Use a targeted Rust change when the feature needs semantic parsing or selection that the stages cannot express. Add shipped TOML to `filters/`. For a local project override, use `.esuna/filters/*.toml`. See the [filter DSL](../../../docs/FILTERS.md).

## Fixture to wrapped command

1. Add a success fixture and an actionable failure fixture with the original status. Assert exact rows where order or identity matters and keep an unsupported-shape control. Use `esuna filters which -- COMMAND` to verify which filter actually owns the command.
2. Use `esuna filters run ID --exit N` with fixture stdin for the filter body. Then run the actual wrapped command in a synthetic project. Check stdout, stderr, and status and count the complete delivered output, including the archive pointer and optional query hint. The presentation layer can fall back to the original when compaction loses the failure body or costs more than raw output.
3. For project filters, check the untrusted and opted-in paths separately. Keep trust and archive state in isolated directories. If output is omitted, delete the synthetic source and recover against the saved oracle. A redacted archive has its own expected bytes. See the [trust tests](../../../tests/trust.rs) and [redaction tests](../../../tests/redact.rs).

## When changing search selection

Check exact ordered `path, line, payload` rows on a regular run, an irregular run, and across files. For repeated `--focus` literals, cover overlapping and missing keys plus false matches in a filename. Verify that one broad child invocation produces an ordered union, with the established preview when required rows cannot fit. Include a known-key native `rg -n -F` control and compare only what each caller could know. See the [numbered search contract](../../../docs/REFERENCE.md#optional-numbered-search-preview).

```sh
cargo run --locked --quiet -- filters test --builtin
cargo run --locked --quiet -- filters test /path/to/project-filter.toml
cargo test --locked --test filters_cli --test search_runs
```

Report required first-view rows, bytes by channel, recovered rows, and any fallback or unsupported shape.
