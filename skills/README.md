# Esuna contributor skills

Choose a skill by the behavior you are changing. See the [roadmap](../docs/ROADMAP.md) for priorities and dependencies and the [outcome history](../evals/OUTCOMES.md) for measured gains and misses.

| What are you changing? | Skill | Try asking | Pair or boundary |
|---|---|---|---|
| Filters or numbered search | [esuna-filter-development](../.agents/skills/esuna-filter-development/SKILL.md) | “Add a focused search preview that keeps every required row.” | Pair with evidence recovery if omitted output must be recovered. Use pipeline parity when shell rewriting changes. |
| Automatic command rewriting or streaming | [esuna-pipeline-parity](../.agents/skills/esuna-pipeline-parity/SKILL.md) | “Compare the FIFO command through the native shell, Esuna CLI, and Claude hook.” | For hook settings, installation, or doctor readiness use hook setup. |
| Hook setup, removal, or doctor | [esuna-hook-setup](../.agents/skills/esuna-hook-setup/SKILL.md) | “Use $esuna-hook-setup to verify Esuna preserves unrelated settings during installation and removal.” | The [Claude setup probe](../.agents/skills/esuna-hook-setup/scripts/probe_claude_setup.py) exercises setup and doctor cases against a built Esuna binary. |
| Missing output, redaction, records, or recovery | [esuna-evidence-recovery](../.agents/skills/esuna-evidence-recovery/SKILL.md) | “Check whether every structured row can be recovered at this byte cap.” | Use filter development when changing first-view selection. |
| Peer comparisons, cost, or latency | [esuna-local-evaluation](../.agents/skills/esuna-local-evaluation/SKILL.md) | “Compare the candidate and baseline with identical inputs and output limits.” | Pair with the feature skill that defines the behavior and oracle. Local fixtures do not establish provider costs or model solve rates. |

## Keep roadmap work testable

Use the [roadmap issue template](../.github/ISSUE_TEMPLATE/roadmap.md) and [readiness tracker](https://github.com/Rynaro/esuna/issues/17). Preserve existing acceptance IDs and issue dependencies. Keep IDs unique across the tracker and give each criterion one observable `THEN` and a matching `VERIFY`. Run `.eidolons/ramza/bin/ramza-ears-lint ISSUE_FILE` when the linter is installed.

For [#18 AC-PIPE-01](https://github.com/Rynaro/esuna/issues/18), the existing FIFO test is `cargo test --locked --test pipe automatic_pipelines_preserve_early_output_and_exit`. The old rewrite withheld the first bytes until the FIFO writer closed. The fix delivers the expected bytes before acknowledgement, then exits while the writer is still open. The test keeps an eligible `tail` rewrite as a control. The P0 and P1 release hold remains until their acceptance evidence is complete.

For [#19 AC-CONFIG-01](https://github.com/Rynaro/esuna/issues/19), compare the exact numeric values immediately after installation. A clean uninstall can restore the backup and mask precision loss. Build the binary and pass its path to the probe.

```sh
cargo build --locked
python3 -B .agents/skills/esuna-hook-setup/scripts/probe_claude_setup.py target/debug/esuna
```

The original 0.15.0 baseline loses numeric precision. The baseline and candidate report the same version, so record each source commit with its probe result. The probe also checks the independent [#22](https://github.com/Rynaro/esuna/issues/22) disabled-hook readiness failure. Record the result for each criterion tested.
