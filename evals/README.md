# Recording a suite run

`esuna eval --suite` replays every scenario, then compares recorded provider usage when both arms have at least `min_runs` runs. Replay token figures are `ceil(bytes/4)`. That number is not a provider bill. A verdict is not a win while a scenario is `not recorded`.

CI runs the suite on the checked-in files only. It does not call a provider and it does not use the network.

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
