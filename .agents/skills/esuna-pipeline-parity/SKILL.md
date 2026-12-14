---
name: esuna-pipeline-parity
description: Preserve native shell behavior when changing Esuna command rewriting, hook responses, pipe shapers, streaming, or process status handling. For finding, installing, or removing hook settings, use esuna-hook-setup.
---

# Esuna Pipeline Parity

Trace a proposed change through the native command, `esuna rewrite`, the relevant host hook, and the shell command the hook actually returns. Compare the CLI and host paths separately. A silent Codex hook can reflect host policy, while Claude or Cursor can still rewrite the same command. Use the host payload and permission cases in [hooks_e2e.rs](../../../tests/hooks_e2e.rs) and the [hook contracts](../../../docs/HOOKS.md).

## Choose the execution path

- Automatic rewriting buffers the producer to EOF before applying a shaper. Leave `head` and count-limited `grep -m` pipelines to the native shell. Use `git diff | tail -50` as an eligible finite control. Explicit `esuna --then` still accepts supported `head` and `grep -m` options and buffers.
- A CLI replacement exits 3 and prints the command. A declined rewrite exits 1 with empty stdout. Run the original shell command when an otherwise allowed hook emits no replacement. On deny or malformed input, assert that Esuna emits no approval or rewrite. A Claude ask may return updated input without a permission decision.
- For changes to split or quoting rules, exercise the affected syntax and a near neighbor that should stay untouched. Compare stdout and stderr independently as bytes, then check exit statuses, signals, and any documented compaction or archive differences. Check `ESUNA_PIPE_STATUS=shell` alongside the unset default when changing explicit shaper status.

## Prove early delivery and termination

Reuse the [FIFO fixture](../../../tests/fixtures/early_pipeline.py) for early-consumer work. Observe the exact first bytes before signaling the writer. Keep the writer open and pace further writes until the command exits. Use a deadline and reap the process group on failure. Include line, binary, and match-limited cases when changing eligibility, with a finite pipeline to prove the rewriter still works.

```sh
cargo test --locked --test pipe --test hooks_e2e
python3 -B tests/fixtures/early_pipeline.py /path/to/esuna
```

Report command, host, first bytes, exit outcome while the writer was still open, and any fallback. For a new shaper or automatic rewrite, require an eligible control and observable parity before extending the matcher. See [rewrite behavior](../../../docs/REFERENCE.md#rewrite-previews-and-shell-expressions).
