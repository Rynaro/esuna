---
name: esuna-local-evaluation
description: Measure a proposed Esuna feature or performance claim with matched local runs against a pinned baseline and applicable native or peer tools. Use for output cost, evidence completeness, latency, memory, and cross-version compatibility.
---

# Esuna Local Evaluation

Choose the smallest existing harness that exercises the claim.

| Claim | Run |
| --- | --- |
| Required rows in a capped first view or search comparison | [Offline outcome evaluation](../../../evals/OUTCOMES.md) |
| Exact structured rows and recovery under a display cap | [Structured benchmark](../../../evals/README.md#structured-output-comparisons) |
| Matched commands, timing, and bounded recovery | [Local benchmark](../../../evals/LOCAL_BENCHMARK.md) |
| Existing fixture regression | [Replay suite](../../../evals/README.md#reproducing-replay-aggregates) |

Before running, fix the workload, matching rule, expected outcomes, display and recovery budgets, seed, binary hashes, and platform. Use equivalent isolated writable data and recall directories. Path length and index availability can change receipt bytes. Compare full native output, baseline and candidate Esuna, and applicable pinned peers. Report scoped native commands given a key separately from tools that need to find it.

Score first-view evidence and bytes, recovery calls and delivered bytes, and final complete cases or exact rows. Count failed and incomplete supported cases in each arm's denominator. List unrun or unsupported cases separately with the reason. Repeat at small and large caps when a limit can reverse the result. The structured screen tied scoped Python on complete cases at 4,000 bytes. Scoped Python led at 256 bytes. For streaming or paging, separate first-output latency, total time, and RSS. Distinguish fresh process startup from warm or persistent runs.

In the structured benchmark, `--baseline` supplies the raw `esuna recall` control. `--host-bytes` changes the first view, and candidate recovery uses a separate 800-byte page cap. To compare old and new structured behavior, run twice with the same raw control, harness revision, trial count, and caps. Pass each version as `--candidate`, then verify that the per-case `input_sha256` and `expected_sha256` match for each trial before comparing results. An invalid page or failed control aborts the run. Report that run as invalid and retain the failing case.

```sh
python3 -B evals/v1_bench.py --baseline /path/to/raw-recall/esuna --candidate /path/to/new/esuna --host-bytes 4000
python3 -B evals/outcome_local.py --search-files /path/to/old/esuna --esuna /path/to/new/esuna --blocks 5 --seed 20261212 --host-bytes 4096 --out /path/to/new-results
python3 -B -m unittest discover -s evals
```

For the search comparison, score the plan, oracle, and records with `evals/outcome_eval.py` as shown in the [multi-file search results](../../../evals/OUTCOMES.md#multi-file-search). Record reproducible commands and the raw result artifacts with the limits and observed tradeoffs. Local runs support claims about those workloads and measured quantities. Provider costs, turns, and solve rates need separately authorized live evidence.
