---
{
  "spec": "engram/1.0",
  "name": "esuna-filter-evidence",
  "id": "egr_f1202a03",
  "version": 1,
  "intent": {
    "does": "Verify Esuna output filters or numbered search previews keep required evidence and save bytes after the archive hint.",
    "use_when": "Testing a TOML filter, measuring any final output expansion from a receipt, or preserving required rows in numbered search and focus.",
    "not_when": "The change is about shell process behavior or typed records and diagnostic paging."
  },
  "risk": {
    "filesystem": "write-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "cargo",
        "esuna",
        "rg",
        "grep"
      ]
    },
    "network": {
      "mode": "none",
      "destinations": []
    },
    "secrets": "none"
  },
  "routing": {
    "positive": [
      "verify a TOML filter keeps build failure evidence",
      "improve numbered search sampling without dropping the only hit",
      "check repeated Esuna focus keys and archive fallback"
    ],
    "negative": [
      "normalize new diagnostics JSON schemas",
      "preserve shell pipeline signals",
      "measure peak memory in a benchmark"
    ],
    "body_digest": "8ccd81f421a3e568fb33a63a4e5cde162779c94da74e0d11a516df18cd5b0ba9"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "8ccd81f421a3e568fb33a63a4e5cde162779c94da74e0d11a516df18cd5b0ba9"
    }
  }
}
---
## Procedure
1. Measure filter savings including any archive hint, and check that protected evidence still survives. Use [filter rails and tests](../../docs/FILTERS.md) and [numbered search behavior](../../docs/REFERENCE.md#optional-numbered-search-preview). For TOML filters, run `cargo run --locked --offline --quiet -- filters test`. Add a fixture with the original status, channels and a hard-to-reconstruct required row. Check success, a real failure and an unsupported shape. Run `esuna filters run git-status < tests/fixtures/git-status.txt` to see the fixture-body view, which keeps two changed files. Then invoke the wrapped command in a synthetic project and check net savings on the presented streams including any archive pointer.
2. For search, start with `cargo test --locked --offline --test search_runs` and review [the numbered parser](../../src/search_runs.rs) and [the sampler](../../src/search_runs/sample.rs). Assert exact `path, line, payload` and order against the original broad command. Exercise a predictable run, an irregular exception, a small file amid large files, mixed path boundaries and a configuration-supplied output flag. Use `ESUNA_SEARCH_RUNS=sample` for opt-in coverage as well as the default path.
3. For `--focus`, test overlapping or duplicate keys, missing keys, a misleading literal in the filename, and multiple real matches. Require one broad child invocation. The payload union keeps exact order and distinct rows. When it or required diagnostics cannot fit, assert the established preview and absence of a focused marker. Include an unsupported, failed or stderr-producing command with its streams and status checked.
4. Check the full published response against the relevant byte budget, allowing for its pointer. With an isolated recall directory, recover omitted rows from the broad archive after deleting the synthetic input. Compare exact rows against an independently saved oracle. Keep a scoped `rg -n -F` control for the known-key case and record what broad context each path delivers.
5. Hand back before and after bytes by channel, required rows kept on the first view, recovery steps, and any unsupported shapes. Preserve an existing failure rail or report the exact change to it.

## Pitfalls
- A fixture-body byte count omits the final archive receipt. Measure the wrapped output before claiming savings.

## Examples
+ "verify a TOML filter keeps build failure evidence"
- "normalize new diagnostics JSON schemas"
