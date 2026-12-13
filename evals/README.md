# Recording a suite run

For subprocess-only comparisons of first-view evidence, scoped recovery, and output size, see the [local matched benchmark](LOCAL_BENCHMARK.md). That runner uses a simulated display cap and makes no provider or solve claims.

For exact first-response task outcomes, run the [offline outcome evaluation](OUTCOMES.md). It generates local fixtures and scores the first response under a simulated display limit without model calls.

`esuna eval --suite` replays every scenario, then compares recorded provider usage when both arms have at least `min_runs` runs. Replay token figures are `ceil(bytes/4)`. That number is not a provider bill. A verdict is not a win while a scenario is `not recorded`.

CI runs the suite on the checked-in files only. It does not call a provider and it does not use the network.

## Local matched command comparisons

`evals/task_bench.py` compares pinned command arms using reset workspaces, randomized matched blocks, exact evidence checks, expected exit status, and at most one eligible recovery. Its default 4,096-byte head/tail projection is a simulation. `--candidate-stream` adds the same candidate binary with live Cargo stderr and a disabled control for the slow Cargo-shaped cases.

Install no project dependencies for the Python tests. They use the standard library:

```sh
python3 -B -m unittest discover -s evals -p test_task_bench.py
```

The evaluation session format can include an optional assertion evidence object on a command call. It names the output stream and exact test-associated lines:

```json
{
  "command": "jest",
  "stderr": "FAIL src/shipping.test.js\n  ● shipping › retains delivery window\n    Expected: 3\n    Received: 2\n      at Object.toBe (src/shipping.test.js:14:21)\n",
  "exit": 1,
  "assertion_evidence": {
    "stream": "stderr",
    "assertions": [
      {
        "test": "  ● shipping › retains delivery window",
        "expected": ["    Expected: 3"],
        "received": ["    Received: 2"],
        "location": "      at Object.toBe (src/shipping.test.js:14:21)"
      }
    ],
    "max_bytes": 4096,
    "recover": true
  }
}
```

Each required line must be present in order within the named test block, with its exact location. Expected and received labels cannot reuse the same line. `max_bytes` applies a prefix cap at the last whole line for each response. When `recover` is true, the evaluator may read one archive only if the output contains its raw archive pointer. The report distinguishes raw first-view evidence, capped first-view evidence, recovered evidence, recovery calls, and recovery bytes.

See [local comparison results](LOCAL_BENCHMARK.md) for pinned versions and reproduction commands.

## Structured output comparisons

The 0.15 local screen compares complete first-view recovery against raw full-file recall with simulated head/tail display, a scoped Python search control, and Esuna. Reproduce the synthetic comparison with the older baseline from PR #15 and the 0.15.0 candidate using these arguments.

```sh
python3 -B evals/v1_bench.py \
  --baseline /path/to/old/esuna \
  --candidate /path/to/new/esuna \
  --trials 5 --host-bytes 4000
```

Across 25 synthetic cases at 4,000 bytes, raw full-file recall completed 7/25 cases and returned 35/380 exact rows at 77,985 projected bytes. Scoped Python completed 20/25 cases with 298/380 exact rows at 35,801 bytes. Esuna completed 20/25 with 299/380 exact rows at 38,878 bytes. Scoped Python outperformed Esuna at 256 bytes. These results are specific to this fixture set and display simulation.

Separate 800-byte runs began at offset zero and recovered all 380 exact rows in 94 responses. This measures pagination over the same fixture set, not agent behavior.

The diagnostic check used four real tool-generated reports, 75 Cargo findings, 102 Ruff findings, 101 ESLint 9 findings, and 101 ESLint 10 findings. Across 379 findings, the normalized output totaled 62,735 bytes from 242,391 input bytes over 18 pages at the 4,000-byte cap. A jq projection check matched the selected fields. This verifies local parser behavior against these producer versions and reports. It does not establish general format coverage or preserve the producer's exit status.

The benchmark compared baseline commit `5814b0a3c4d026d42bb78dbb0ccbdd8552e9fb11` with candidate `4d50ada`. The benchmark, report checks, and jq parity outputs are local artifacts. No provider calls or cost measurements were made.

## Reproducing replay aggregates

Run this from the repository root with Cargo and `jq` installed. The fresh recall directory keeps archive path length stable for the replay output. The eval command adds `/eval` beneath `ESUNA_RECALL_DIR`, so use a 23-byte directory name as shown. Recall paths affect the displayed result.

```sh
d=$(mktemp -d /tmp/esuna-chart.XXXXXX)
ESUNA_RECALL_DIR="$d" \
ESUNA_CONFIG="$d/config.toml" \
ESUNA_DATA_DIR="$d/data" \
ESUNA_HISTORY=1 \
ESUNA_COLLAPSE=0 \
ESUNA_FILTERS='' \
ESUNA_NO_PROJECT_FILTERS=1 \
cargo run --quiet --locked -- eval --suite evals/scenarios --runs evals/runs --pricing evals/pricing.toml --json |
jq '[.scenarios[] | {
  bytes_raw: ([.replay[].bytes_raw] | add),
  bytes_filtered: ([.replay[].bytes_filtered] | add),
  calls: ([.replay[].calls] | add),
  est_tokens_raw: ([.replay[].est_tokens_raw] | add),
  est_tokens_filtered: ([.replay[].est_tokens_filtered] | add)
}] as $s | {
  scenarios: ($s | length),
  calls: ([$s[].calls] | add),
  bytes_raw: ([$s[].bytes_raw] | add),
  bytes_filtered: ([$s[].bytes_filtered] | add),
  est_tokens_raw: ([$s[].est_tokens_raw] | add),
  est_tokens_filtered: ([$s[].est_tokens_filtered] | add)
}'
```

The checked-in suite has 14 scenarios and 53 commands. Aggregated bytes are 525,736 raw and 51,284 displayed, a 90.2% reduction. The median per-scenario byte reduction is 41.9%. Large generated inputs dominate the aggregate, and the same diff appears in two scenarios. Replay output counts recall pointers and hints. The suite contains no provider runs, so these replay estimates are not a provider bill.

## Small accuracy pilot

A separate pilot on 12 December 2026 used GPT-6 Luna low for two short evidence-reading tasks. It ran once per condition per task. Both raw and Esuna sessions got 9/9 fields correct on the failure and Git status task and 3/3 on the 180-match search task, for 12/12 in each arm. Search evidence was identical and neither arm used recall. Session tokens were 27,368 raw and 27,339 with Esuna, a difference of 29 tokens or 0.11% fewer.

This pilot followed the search safeguards and preceded the later large-file, Git diff, and successful Cargo optimizations. It does not measure accuracy on the large replay scenarios, and these two tasks cannot establish general accuracy equivalence.

## Arms

Record both arms from the same prompt, the same git commit, and the same model label.

- Arm A, hooks off. Disable esuna (`ESUNA_DISABLED=1`, or run the host with the hook uninstalled). Write `evals/runs/<scenario>/raw-<n>.json`.
- Arm B, hooks on. Write `evals/runs/<scenario>/esuna-<n>.json`.

`<n>` starts at 1. Record at least five runs for each arm unless the scenario file sets a different `min_runs`. Do not stop early because one arm looked better on a single run. A file named `_example-*.json` is not a run.

## Run record

`usage` is the provider usage object. `cost_usd` is optional. When it is absent, the suite prices the token counts with `evals/pricing.toml`. Those rates are placeholders until a row names a source URL and the date it was read. A recorded `cost_usd` is used as the billed cost for that run.

```json
{
  "usage": {
    "uncached_input": 0,
    "cache_read": 0,
    "cache_write": 0,
    "output": 0,
    "turns": 0,
    "cost_usd": null
  },
  "outcome": "pass",
  "model": "placeholder",
  "notes": ""
}
```

`outcome` is `pass` or `fail`. `model` selects the pricing row when `cost_usd` is null. `notes` is free text and is not scored.

The priced cost, when `cost_usd` is omitted, is:

```text
(uncached_input * input_per_million
  + cache_read * input_per_million * cache_read_multiplier
  + cache_write * input_per_million * cache_write_multiplier
  + output * output_per_million) / 1000000
```

## Verdicts

Layer 1 replays `sessions` with `esuna eval`. A fidelity violation exits 1.

Layer 2 runs only when each arm has at least `min_runs` records. The first match wins:

1. MoreTurns — median esuna turns is greater than median raw turns plus `--turn-tolerance` (default 0).
2. CacheFracture — median cache read is down and median uncached input is up. One paired run with that shape is a warning when the medians are not.
3. CostRegression — median cost is up and the ranges do not overlap (`esuna min > raw max`). Overlap is inconclusive and exits 0.
4. Success regression — esuna has more than one fewer `pass` outcome than raw.
5. Ok.

Fewer than `min_runs` in either arm is `not recorded`, printed as `n=<k> (<min_runs> required)`. That is not a win.

With `--fail-on-regression`, MoreTurns, CacheFracture, CostRegression, and a success regression exit 2. Without that flag they still print and the process exits 0. Inconclusive, not recorded, and ok exit 0. Fidelity violations exit 1 either way.

The report shows run counts, turn delta, cache-read delta, cost delta, ranges, and the verdict. It does not print a percentage unless `n` is shown with it.
