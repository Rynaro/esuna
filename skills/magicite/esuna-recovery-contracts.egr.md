---
{
  "spec": "engram/1.0",
  "name": "esuna-recovery-contracts",
  "id": "egr_f1202a04",
  "version": 1,
  "intent": {
    "does": "Verify exact archive recovery, diagnostic rows, and complete structured pages, including retries for oversized records and exact continuation.",
    "use_when": "Changing recall, records, diagnostics, gzip decoding, JSON validation, retrying an oversized row, a stateless cursor, or snapshot sessions.",
    "not_when": "The task only affects what a first-view search or filter displays, or compares already validated tools."
  },
  "risk": {
    "filesystem": "write-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "cargo",
        "esuna",
        "python3"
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
      "reproduce Esuna recall cutting off concatenated gzip members",
      "test escaped duplicate JSON keys in records selection before paging",
      "verify byte caps and retry continuation for diagnostics"
    ],
    "negative": [
      "upgrade Claude host setup",
      "select useful numbered search changes",
      "benchmark peer parity of a released build"
    ],
    "body_digest": "9cdfd5c6865ae8a25506294308c9dd7cac313b955543c7658b3afd1e256edc32"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "9cdfd5c6865ae8a25506294308c9dd7cac313b955543c7658b3afd1e256edc32"
    }
  }
}
---
## Procedure
1. Read [the CLI reference](../../docs/REFERENCE.md#output-recall-and-privacy), [#20](https://github.com/Rynaro/esuna/issues/20) and [#21](https://github.com/Rynaro/esuna/issues/21). Run `cargo test --locked --offline --test recall_bounds --test records --test diagnostics` as a starting point. Pin the exact raw bytes separately from Esuna output.
2. For `recall`, generate a concatenated gzip stream with a logical line split across independently compressed members. Compare direct output to the decoded byte concatenation. Check `--lines`, `--head`, `--tail`, `--grep` and bounded `--fixed-strings` with the same decoded oracle. Page literal matches at a small cap, collect ordered rows including original terminators, and repeat through a snapshot session. Use capped output with increasing cursor positions. Corrupt the last trailer and truncate the last member in separate tests. For each supported path, require failure and no successful partial page or usable continuation. Compare archive matching IDs on a valid JSONL fixture with `esuna records --format jsonl --archive ARCHIVE_PATH`.
3. For `records`, check JSON and JSONL with missing and explicit null, escaped JSON Pointer characters, repeated names in distinct objects, and large numeric tokens preserved exactly. Reject duplicate decoded keys in a nested object, including escaped equivalents such as `"path"` and `"\u0070ath"`. Exercise whole rows, projected objects, leaf selection, a later nonmatching row, and invalid object literals in `--where`. Require status 1 with empty stdout before any page. Use an independent input generator or byte-level JSON comparison. A permissive decoder can silently collapse duplicate keys.
4. For `diagnostics`, compare exact tuples and multiplicities from an independent oracle. Include findings without locations. Cargo compiler-only JSONL such as `cargo test --offline --no-run --message-format=json` is a passing control. Ordinary test runner text mixed into that stream is invalid. Capture the producer status separately from Esuna normalization.
5. For each structured-page test, verify the response schema version, encoded byte cap and status. Status 0 is complete, 3 means another page or a retry is needed, and 1 indicates invalid input or a command error. With a 1-byte cap, exit 3 can have empty stdout because the response envelope cannot fit. Increase the cap before attempting to parse a page. If the page reports `required_bytes`, meet that minimum when retrying the same `next_offset`. An empty or zero-row response at an insufficient cap may omit the hint. Increase the cap within the supported limits at the same offset. For stateless literal recall, preserve the archive and literal set between cursor requests. Changing decoded content or the literals invalidates the cursor. A running page session keeps its snapshot even when the archive is deleted. Drain stdout and stderr concurrently and send one newline only after receiving the continuation cursor on stderr. Collect every page and assert no duplicated, skipped, or truncated row.
6. Return the fixture construction, byte or row oracle, exact CLI invocation, regression status and completion evidence. On 0.15.0, recall can stop after the first gzip member and records can return a projected object with ambiguous decoded keys. Retest both requirements independently.

## Pitfalls
- An unchanged offset after an oversized row requires a larger cap. Sending the same request again can loop.

## Examples
+ "reproduce Esuna recall cutting off concatenated gzip members"
- "upgrade Claude host setup"
