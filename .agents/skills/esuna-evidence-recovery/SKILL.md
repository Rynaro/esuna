---
name: esuna-evidence-recovery
description: Change Esuna archive, query, recall, records, or diagnostics contracts when omitted evidence must be recovered exactly, paged within a byte cap, validated, or stored safely.
---

# Esuna Evidence Recovery

Pin an independent oracle before changing the implementation. For archives, use the exact stored bytes or their explicitly redacted form. For structured streams, derive ordered rows or tuples with multiplicity, including missing fields, separately from Esuna output. Choose the contract you are changing in the [CLI reference](../../../docs/REFERENCE.md#output-recall-and-privacy).

- **Archive and query.** Compare raw recall and each affected lookup mode to the oracle. A concatenated gzip fixture should split a line across members. Test a corrupt or truncated final member and reject a partial result presented as complete. Verify recall works without an index, and use a synthetic sentinel to confirm that redaction affects stored content and indexed chunks. See [recall tests](../../../tests/recall_bounds.rs), [query tests](../../../tests/query_cli.rs), and [redaction tests](../../../tests/redact.rs).
- **Literal recall pages.** Follow stderr cursors and compare all rows byte for byte, including separators, duplicate-valued physical lines, and final status. Budget stdout and stderr together. Retry the same position with a higher cap when the next row does not fit. Cursor requests bind to the archive and literals. A running page session remains on its snapshot even if the archive changes. Drain both streams concurrently and send one newline after each cursor. Reuse the [page session driver](../../../evals/recall_session.py) when testing clients.
- **Records and diagnostics.** For records, cover projected objects, unselected branches, null versus missing, and escaped JSON Pointer segments. Use raw JSON with duplicate decoded keys such as `"path"` and `"\u0070ath"` to test rejection without losing the duplicate in a permissive parser. For diagnostics, pin producer versions and compare exact tuples. Keep the producer exit status separate from parser output.
- **Structured paging.** Check the schema version, encoded bytes, and exit state. Exit 0 completes the result, 3 requires continuation or a larger cap, and 1 denotes invalid input or a command error. A cap too small for the envelope can yield empty stdout at exit 3. When blocked on an oversized row, respect `required_bytes` if present and retry the same `next_offset`. Confirm eventual completion with every expected row in order.

```sh
cargo test --locked --test recall_bounds --test query_cli --test redact
cargo test --locked --test records --test diagnostics
```

Report the fixture, mode, page or byte oracle, and the exact failing and passing observations. For compatibility changes use the [documented stability guarantees](../../../docs/COMPATIBILITY.md).
