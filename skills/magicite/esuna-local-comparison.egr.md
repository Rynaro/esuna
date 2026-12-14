---
{
  "spec": "engram/1.0",
  "name": "esuna-local-comparison",
  "id": "egr_f1202a06",
  "version": 1,
  "intent": {
    "does": "Benchmark raw output, native scoped commands, Esuna and pinned peers under one display limit. Count successes, failures, and follow-up bytes.",
    "use_when": "Measuring a local feature gain, reproducing an Esuna benchmark, or checking comparative compatibility or latency.",
    "not_when": "The task needs live agent solve rates, provider calls, feature implementation, or a single command correctness fix."
  },
  "risk": {
    "filesystem": "write-project",
    "subprocess": {
      "mode": "declared-tools",
      "tools": [
        "cargo",
        "python3",
        "esuna",
        "rg",
        "grep",
        "rtk",
        "tokf"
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
      "evaluate Esuna records against baseline under identical display budgets",
      "measure Esuna peak RSS and time to first output",
      "rerun a pinned local Esuna RTK tokf comparison"
    ],
    "negative": [
      "run live models to measure solve rates",
      "write EARS roadmap requirements",
      "implement archive validation"
    ],
    "body_digest": "8d9a26dc4686ea2d45d1149bd2c6678d99e7f31fdcbfd62707f8192a2d778c66"
  },
  "origin": {
    "channel": "authored",
    "verification_status": "pending",
    "content_hashes": {
      "body_sha256": "8d9a26dc4686ea2d45d1149bd2c6678d99e7f31fdcbfd62707f8192a2d778c66"
    }
  }
}
---
## Procedure
1. Set a shared display limit for the local benchmark. Include raw producer output, an applicable native control, Esuna, and pinned peers. Record failures and recovery bytes. See [the evaluation outcomes and commands](../../evals/OUTCOMES.md), [#24](https://github.com/Rynaro/esuna/issues/24) and [#25](https://github.com/Rynaro/esuna/issues/25). Fix the workload, oracle, caps, platform, tool versions, binary hashes and seed before measuring. For structured comparisons use `python3 -B evals/v1_bench.py --baseline BASELINE --candidate CANDIDATE --host-bytes 4000`. For numbered file search use `python3 -B evals/outcome_local.py --search-files BASELINE --esuna CANDIDATE --blocks 5 --seed 20261212 --host-bytes 4096 --out NEW_DIRECTORY`. Add applicable pinned peers with `--rtk PATH` and `--tokf PATH`. Score its generated plan, oracle and records with `evals/outcome_eval.py`.
2. Compare full native output, an applicable targeted native command, baseline and candidate Esuna, and applicable pinned peers. Give each arm the same fixture and display rule. If a scoped arm receives a known key or other input advantage, record that separately. Give each arm an isolated writable temporary home. Set equivalent `ESUNA_DATA_DIR` and `ESUNA_RECALL_DIR` paths with matching lengths. Record whether the archive index is available because a query hint can change the displayed bytes. List uninstalled tools, unsupported combinations, flaky results and scored failures. Keep the denominator visible.
3. Score complete cases and exact rows or normalized diagnostic tuples, including multiplicity and the producer status. Report first-view bytes and completeness separately from total delivered bytes, page or recovery calls, and final completeness. In the [recorded 25-case screen](../../evals/README.md#structured-output-comparisons), Esuna and scoped Python each complete 20 cases at 4,000 bytes, while scoped Python leads at 256 bytes. Check for that kind of reversal before generalizing. Repeat with tighter and wider caps where the conclusion depends on the limit. Measure and report regressions as well as gains.
4. For latency or peak RSS, capture raw per-sample observations with runner, workload size and units. Include time to first output, wall time and peak resident memory where available. Separate process startup from warm or persistent sessions and preserve workload-specific baselines. Use repeatable inputs to verify any threshold or confirmation rule independent of noisy wall-clock results.
5. Save source revision, binary hashes, fixture IDs, commands, configuration and observations with the report. State exactly which endpoints were compared. Local display and runtime results support local performance claims. Keep provider cost, model turns and task success out of the conclusions unless they were measured under a separately authorized evaluation.
6. Use `python3 -B -m unittest discover -s evals` to check harness changes. Report each measured benefit alongside the cases it covers and any losses.

## Pitfalls
- Treat the larger-cap single-call control as a separate result when small-cap paging favors a persistent session.

## Examples
+ "evaluate Esuna records against baseline under identical display budgets"
- "run live models to measure solve rates"
