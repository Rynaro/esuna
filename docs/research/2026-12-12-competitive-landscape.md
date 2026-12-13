# Esuna competitive landscape and product opportunities

**Research date** 2026-12-12 · **Baseline** `Rynaro/esuna` at commit [`050cbe297d3bcbd8290de1449d60d6020fac2cd1`](https://github.com/Rynaro/esuna/tree/050cbe297d3bcbd8290de1449d60d6020fac2cd1) · **Audience** Esuna maintainers · **Delivery plan** [Esuna roadmap](../ROADMAP.md)

## Executive summary

Keep Esuna focused on reliable command results and exact, bounded recovery. Judge improvements by verified task outcomes, elapsed time, and observed usage across complete attempts. The strongest near-term work is byte safety, evidence needed for the next action, and recovery that returns the requested lines within a predictable budget.

The attached December 11 blueprint is a useful historical inventory, but its P0 parity backlog is stale against this checkout. Esuna now has an ordered schema-v2 filter pipeline, output budgets, pipeline support, project-filter trust, four host integrations and an installer, bounded redacted archives, indexed overflow search, local history, discovery, and evaluation support. The current gap is evidence of end-to-end benefit and a small number of concrete safety and retrieval defects. See the [CLI reference](../REFERENCE.md), [filter reference](../FILTERS.md), [hook reference](../HOOKS.md), and [evals/README.md](../../evals/README.md).

The published fixture replay reproduced exactly 14 scenarios and 53 calls, with 525,736 raw bytes and 51,284 displayed bytes. Four scenarios produced 92.85% of the bytes saved. Provider usage was unrecorded in all 14 scenarios. In a separate synthetic search experiment, Esuna’s first response hid the requested record. Its existing `recall --grep` recovered the exact line efficiently. This points toward improving first-result evidence and recovery behavior, not adding another broad compression layer.

One safety issue is release-blocking for claims of transparent wrapping. A fresh `cat` test changed a non-UTF-8 byte from `ff` to UTF-8 replacement bytes. The wrapper returned success and created no recovery archive. Fix and test byte fidelity, status, and raw bypass before broadening automatic transformations.

## What this research establishes

The report distinguishes local measurements, published evidence, and proposals. Local measurements establish behavior of this build, not model savings. Published benchmark results vary in task, host, cache policy, and independence. Proposed thresholds are decision gates, not measured Esuna results.

This was a source review and local, provider-free experiment. Competitor binaries were not installed or run. No paid model trials or live user transcripts were used. Esuna still lacks replicated, attributable provider runs for representative tasks and host-visible outputs under pinned host versions.

Follow-up local comparisons, including pinned RTK and tokf binaries, are documented separately in the [local benchmark report](../../evals/LOCAL_BENCHMARK.md). They do not change the scope of this source review or establish provider outcomes.

## Current baseline and correction to the blueprint

At the pinned checkout, `filters list --json` reports 34 built-in filters. The project has schema-v2 stages, failure-first output budgets, selected pipeline wrapping, trusted project filters, installer and doctor commands, four host integrations, local history and discovery, recall archives, FTS5 overflow search, repeat collapse, JSON evaluation output, and 14 replay scenarios. It also has an Apache-2.0 license, Linux and macOS CI, an MSRV check, and a tag-based release workflow. Indexed search and repeat collapse share the history setting. Disabling history leaves archive storage and recall available but disables FTS search and repeat collapse. Archive redaction is best-effort. See [Cargo.toml](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/Cargo.toml), [CI](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/.github/workflows/ci.yml), [release workflow](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/.github/workflows/release.yml), [filter reference](../FILTERS.md), and [CLI reference](../REFERENCE.md).

| Blueprint item | State at baseline | Remaining question |
|---|---|---|
| DSL, caps, exit-code branches, failure-first filtering | Shipped in schema v2 | Do exact diagnostic and identifier anchors survive every cap and host output limit? |
| Pipeline and trust support | Shipped for constrained cases | Are shell semantics, exit status, and raw behavior preserved across host integrations? |
| Installer, doctor, project history, discovery, indexed archive search | Shipped | Do the host hooks install and replace results correctly on pinned versions? |
| More commands and parsers | 34 filters shipped | Which uncovered commands produce frequent, model-visible excess after native truncation? |
| Provider A/B and session-level eval | Framework and 14 offline scenarios shipped | Does Esuna improve verified solve cost, task success, or elapsed time on repeated tasks? |
| Streaming and exact binary preservation | Streaming remains absent; byte corruption reproduced | Can matched output preserve arbitrary stdout and stderr bytes, cancellation, and process status? |

The blueprint's cited tokbench N=1 pilot is separate from Esuna's own pilot and has since been superseded by tokbench's completed matrix described below. Esuna's [`evals/README.md`](../../evals/README.md) summarizes a December 12 pilot on two tasks with one run per arm per task. Task fields matched, and session totals were 27,368 versus 27,339 tokens. The difference was 29 tokens, or 0.11%. The pilot predates several current filters and is too small to support a cost claim.

## Local measurements

### Published replay, independently reproduced

Using the documented recipe in [`evals/README.md`](../../evals/README.md) and the prebuilt release executable, the replay returned 14 scenarios, 53 calls, 525,736 → 51,284 raw/displayed bytes, and 131,440 → 12,827 estimated output tokens. It recorded zero fidelity violations. All 14 provider-usage verdicts were `not recorded`.

| Scenario | Raw bytes | Displayed bytes |
|---|---:|---:|
| `file-read-large` | 204,838 | 1,943 |
| `git-diff-large` | 47,982 | 837 |
| `git-fs-flow` | 49,536 | 2,259 |
| `grep-flood` | 147,783 | 4,578 |

Those four rows account for 440,522 of 474,452 saved bytes, or 92.85%. Across the other ten scenarios, bytes fell 44.9%. The median scenario reduction was 41.9%. These figures describe fixture output, not billed savings. Replay calls the presenter directly, disables repeat collapse, skips host hooks and subprocess behavior, and does not perform a recovery action. The eval verdict ordering can also pass `not recorded` or inconclusive provider usage. See [`src/eval.rs`](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/src/eval.rs) and the [evaluation notes](../../evals/README.md).

### Synthetic search and recovery

A fresh locked, offline release build was run at the current commit. The test generated 3,000 ASCII log lines. Line 1,500 contained `request LARK731 result cobaltviolet`; each line otherwise matched the broad term `auditrecord`. Settings and archives were isolated in a temporary directory. All commands exited 0 with empty stderr. Counts include Esuna’s pointer and query hint.

| Path | Calls | Total stdout bytes | Target record present? |
|---|---:|---:|---|
| Native broad `rg auditrecord` | 1 | 331,899 | Yes |
| Broad `rg` through Esuna | 1 | 17,768 | No |
| Esuna plus `query` for `LARK731` | 2 | 21,768 | Yes, in a 4,000-byte indexed-query result |
| Esuna plus `recall --grep LARK731` | 2 | 17,885 | Yes, exact 117-byte line |
| Esuna plus full archive recall | 2 | 349,667 | Yes |
| Native `rg LARK731` when the key is known | 1 | 117 | Yes |

This shows both the value and the limit of the existing archive. Exact-term recall is already present and uses fewer bytes than broad native search in this controlled case. When the identifier is known and the original file is still available, native scoped search is one call and returns the same line in 117 bytes. An archived, ephemeral result whose search key is not known is a different task. The indexed query output was 4,000 bytes including its heading and clipped content. With an explicit `query --max-bytes 500`, it exited successfully while omitting the matching line. Together with the initial response, this capped path used 18,268 bytes and still failed to show the requested record. See [`src/overflow.rs`](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/src/overflow.rs) and the [recall/query CLI reference](../REFERENCE.md).

### Byte-preservation control

Native `cat` on the 13-byte input `before\xffafter\n` returned the original `ff`. Matched Esuna execution returned 15 bytes, substituting `ef bf bd`. Explicit `ESUNA_DISABLED=1` on the wrapped execution had the same result. All statuses were 0 and no archive was created. The behavior reproduces on the fresh build. See [`src/exec.rs`](https://github.com/Rynaro/esuna/blob/050cbe297d3bcbd8290de1449d60d6020fac2cd1/src/exec.rs). The environment variable does not bypass direct CLI execution in this path, though inline assignments are handled by rewrite logic. Add byte-for-byte stdout and stderr controls, status and signal checks, and verify raw execution separately from rewrite bypass.

### Synthetic Jest-shaped failure output

A synthetic check exercised a failing Jest-shaped report written to stderr. With one, eight, and twenty unchanged context rows on each side of two adjacent changed schedule pairs, raw-to-displayed line counts were 59→40, 87→40, and 135→40. The first result showed one changed pair. The larger two showed neither, although both suite titles and stack frames remained. Both the stand-in and the wrapped command exited 1. Full recall recovered the original stderr byte for byte. The offline `eval` path reported zero fidelity violations for the unannotated command. This shows that the current checks do not require those exact values to remain visible. It does not establish behavior on real Jest output. The report came from a local stand-in, without Jest or a provider.

## Competitor and adjacent-tool patterns

These are documented capabilities and reported results, not a uniform benchmark. Every comparison should pin the version, edition, arguments, host, and native output limits.

| Tool | Useful pattern and evidence | Esuna implication |
|---|---|---|
| [RTK](https://github.com/rtk-ai/rtk) | Broad command filters, recall storage, installation and hooks. The v1.3.0 release adds recall output by invocation. Its complete distribution includes a BUSL-1.1 engine, so specify whether comparisons use its open-source or full edition. [Release](https://github.com/rtk-ai/rtk/releases/tag/v1.3.0), [license and editions](https://github.com/rtk-ai/rtk#license) | Compare selected real workflows under a pinned edition. Include recovery bytes and total task outcomes. Esuna already has much of the blueprint’s listed filter and installer parity. |
| [tokf](https://github.com/mpecan/tokf) | Declarative command filters and a verifier for deterministic output. Optional richness checks flag unusually rare strings that were lost. [v0.2.55 release](https://github.com/mpecan/tokf/releases/tag/tokf-v0.2.55), [richness checks](https://github.com/mpecan/tokf#richness-checks) | Treat rare-identifier loss as a warning signal. Keep semantic assertions for required evidence and deterministic byte checks for stable filters. |
| [squeez](https://github.com/claudioemmanuel/squeez) | Per-session context, content-free JSON or OTLP output, tested filter packs, and advice before expensive calls. [v1.50.0 release](https://github.com/claudioemmanuel/squeez/releases/tag/v1.50.0) | Consider opt-in content-free telemetry and a host round-trip check in `doctor`, once host behavior is covered. |
| [skim](https://github.com/dean0x/skim) | AST-aware diff breadcrumbs retain declaration context, coordinates, and a raw-hunk fallback. [Git diff behavior](https://github.com/dean0x/skim#git-output-compression) | Test diff assistance on coding tasks. Never replace raw patch output when tools or the task need exact patch semantics. |
| [sqz](https://github.com/ojuschugh1/sqz) | v2.2.0 records fixes for short sensitive lines stored or indexed, repeat references costing more than the original, and missing recovery hints for lossy JSON. [Release](https://github.com/ojuschugh1/sqz/releases/tag/v2.2.0), [reference escape hatch](https://github.com/ojuschugh1/sqz#dedup-escape-hatch) | Add short-secret, pointer-plus-stderr cost, JSON equality, repeated-result, expired-pointer and post-compaction checks. |
| [TokenSaver](https://github.com/mhsenam/claude-codex-token-saver) | Makes bounded output slices available through native integrations or MCP and shares policy across hosts. [Mechanism](https://github.com/mhsenam/claude-codex-token-saver#how-it-works), [host matrix](https://github.com/mhsenam/claude-codex-token-saver/blob/main/docs/hosts.md) | Esuna already has archive search and grep recall. Test discoverability and bounded exact-line retrieval before adding another generic tool surface. |
| [Context Compress](https://github.com/Open330/context-compress) | A Context Mode derivative that uses output shape and stated intent for JSON, NDJSON and repetitive logs. Its ordinary wrapper does not index omitted output. Explicit paths provide indexed access. [Modes](https://github.com/Open330/context-compress#beyond-mode-selection), [retention scope](https://github.com/Open330/context-compress#why) | Try format-aware output only where fixtures prove benefit. Its public byte benchmark changes arguments and color settings between arms and lacks task-quality checks, so do not use the headline as parity evidence. [Benchmark source](https://raw.githubusercontent.com/Open330/context-compress/main/scripts/benchmark-vs-rtk.ts) |
| [Distil](https://github.com/dshakes/distil) | Publishes held-out next-action agreement and recovery results. Its maintainers report 78.0% agreement for a served strategy with recovery versus 94.1% for two native calls. [Evidence](https://github.com/dshakes/distil#-the-proof), [shell behavior](https://dshakes.github.io/distil/shell.html) | Score exact shipped behavior against a native self-consistency control and verified task success. Byte totals alone miss action changes. |
| [Kuro Lean](https://github.com/kurovu146/kuro-lean) | Maintainer benchmark with 3 runs per arm reports an initial +14% median cost and +38% turns, then +6% cost and 0% turn change after allowing tiny outputs through. [End-to-end benchmark](https://github.com/kurovu146/kuro-lean#end-to-end-kt-bench) | Keep small and already concise outputs in the benchmark to detect added overhead. These are small, maintainer-run trials, not independent confirmation. |
| [Lean Ctx](https://github.com/yvgude/lean-ctx) | Read modes, same-output references, search composition and on-demand tool loading. Its documentation describes cache-bounce observations without task-completion feedback. [Daily use](https://github.com/yvgude/lean-ctx/blob/main/docs/reference/02-daily-use.md), [context engineering](https://github.com/yvgude/lean-ctx/blob/main/docs/reference/07-context-engineering.md) | Test repeated reads and fresh-process reference expiry. Esuna has repeat collapse already; the open question is whether it preserves useful context and saves complete task effort. |
| [Context Mode](https://github.com/mksglu/context-mode) | Its plugin can expose bounded searchable output and retrieve selected context. The maintainer's live small-task A/B and offline fixture byte benchmark measure different outcomes. [Plugin](https://github.com/mksglu/context-mode), [live results](https://github.com/mksglu/context-mode/blob/main/bench/RESULTS.md#final-ab-after-final-push), [fixture results](https://github.com/mksglu/context-mode/blob/main/bench/g-overhead/README.md#g-session-total) | Compare host-visible exact evidence, recovery calls, and cost on the same task set. Keep the small-task overhead control and distinguish live usage from scripted fixture bytes. |
| [Headroom](https://github.com/headroomlabs-ai/headroom) | Its context compression and recovery tools include references to selected output slices. The tokbench completed matrix reports its arm inside the native observed range for one task. [CCR docs](https://github.com/headroomlabs-ai/headroom/blob/main/docs/content/docs/ccr.mdx), [tokbench ledger](https://github.com/Entelligentsia/tokbench/blob/main/results/INDEX.md) | Compare retrieval references after compaction, expiry, and a failed rerun. Count extra tool calls and the complete task result under identical host limits. |

### Host-native alternatives

Host behavior changes what Esuna can observe and what the model receives. Codex documents per-model-request `PostModelRequest` events with nullable token usage and attempt information. This offers a path to observe model usage without rewriting provider traffic. Codex applies model output policy before `PostToolUse`, whose response cannot transparently replace every tool output. Blocking feedback can reject nested Code Mode promises. [Codex hooks](https://learn.chatgpt.com/docs/hooks#premodelrequest-and-postmodelrequest), [Codex PostToolUse contract](https://learn.chatgpt.com/docs/hooks#posttooluse), [Codex output limits](https://learn.chatgpt.com/docs/config-file/config-reference), [Codex command-output source](https://github.com/openai/codex/blob/main/codex-rs/core/src/tools/context.rs).

Claude Code documents shape-matched `updatedToolOutput` for built-in Bash and MCP tools. Its hook retains original output in pre-hook telemetry, so it does not erase the host’s original record. Native Code Mode can group tool execution and return selected data, but it is experimental, version- and model-scoped, and limited to specific interactive surfaces. [Claude PostToolUse](https://code.claude.com/docs/en/hooks#posttooluse-decision-control), [Claude Code Mode](https://code.claude.com/docs/en/code-mode).

Compare each host alone, Esuna alone, and the combination using the same native output limits. Record child output, Esuna output, host-visible output, mandatory evidence, host version, and tool-call count. A post-tool hook cannot recover output already truncated by the host. Price hook instructions, tools, or schemas on short no-op tasks as well as on tasks that use recovery.

## What outcome studies say

Published studies show that smaller tool results can coincide with lower, unchanged, or higher complete-task usage. Their task sets, hosts, cache treatment, and outcome measures differ, so use them to design tests rather than predict Esuna's gains.

The independent [JetBrains SkillsBench study of RTK](https://blog.jetbrains.com/ai/2026/07/rtk-claude-code-token-savings/) pinned RTK v0.43.0, Claude Code 2.1.201, Sonnet 5, Harbor 0.18, and headless bypass-permissions mode. Across 80 clean paired low-effort trials, it reported a +7.6% median paired cost change, +13.8% turns, and +14.3% cache reads. High-effort median cost changed +0.1% with no clear effect. Its replay covered 349 of 1,056 shell calls and 19.7% of tool-result characters. The study also found that native host truncation could make some credited byte reductions invisible to the model. These results apply to that setup. See the [methodology notes](https://blog.jetbrains.com/ai/2026/07/rtk-claude-code-token-savings/#methodology-notes).

The [tokbench completed run ledger](https://github.com/Entelligentsia/tokbench/blob/main/results/INDEX.md) supersedes the earlier N=1 tool pilot cited in the blueprint. Its June confirmatory R01–R14 matrix used five native runs and three per tool arm for one TypeScript fix across isolated Forge/pi phases. It used Ollama Cloud and did not apply prompt-cache discounts. Median native billed input was 2,183,153 tokens, with a run range of 1,894,592–2,705,356. Reported arm medians were 3,015,055 for Lean Ctx 3.7.5 (+38.1%), 2,839,459 for RTK 0.42.2 (+30.1%), and 2,571,467 for Headroom 0.23 (+17.8%). Headroom's median was within the observed native range. The other two were above it. These are descriptive medians for one task, not paired treatment effects or causal proof of increased cost. Isolated phases also prevented some cross-phase repeat-reference behavior. See the [protocol](https://github.com/Entelligentsia/tokbench/blob/main/bench/PROTOCOL.md).

Context Mode's [maintainer A/B results](https://github.com/mksglu/context-mode/blob/main/bench/RESULTS.md#final-ab-after-final-push) report five small tasks with three runs per task and arm on Claude Code 2.1.303 and Sonnet 5.5 at low effort. All 15 sessions passed in each arm. Median session input, including cache reads and writes, was 36,184 with the plugin off and 38,210 with v2. The reported +5.7% is the median of per-task percentage changes. Reported costs were $0.330 and $0.359. In a later run the small-task increase remained around 5.6%, while large-task results shifted from a 19.6% increase to a 3.8% decrease. The results varied by workload and iteration. See the [later run](https://github.com/mksglu/context-mode/blob/main/bench/RESULTS.md#final-ab-3-after-the-replace-and-threshold-work).

Context Mode's fixture result measures bytes, not task outcomes. Its 99.4% headline is the median reduction across 36 eligible fixture rows with at least 10 KB of output, with five scripted runs per row. One scripted debugging example fell from 281,261 input bytes to 3,266 bytes including three searches. These fixtures did not involve model behavior or provider usage. See the [fixture benchmark](https://github.com/mksglu/context-mode/blob/main/bench/results/2026-11-01-darwin-arm64.md) and [debugging case](https://github.com/mksglu/context-mode/blob/main/bench/g-overhead/README.md#g-session-total).

Three recent preprints offer test ideas, not Esuna forecasts. [Agency](https://arxiv.org/html/2611.12122v1#S5.SS2) studies deterministic result compaction. Its prose says cost fell 3%, while Table 4 values imply about 5%. Both report roughly 6% fewer cache-read tokens. Larger reductions combine multiple techniques and cannot be assigned to compaction alone. [Recoverable Context Compression](https://arxiv.org/html/2612.12493v1#S5.SS5) reports task-dependent benefits from exact observation pointers plus retrieval, and describes cases where evidence was opened but never retrieved or was retrieved and misused. [Physical Cost of Context](https://arxiv.org/html/2610.34763v1#S4) reports that rolling context reduction can lower logical prompt size while increasing uncached prefill in its evaluated setting. These motivate measuring first-response evidence, targeted recovery, cache buckets, and follow-up actions.

## Product direction

The evidence supports three priorities. Preserve bytes and process behavior before broadening automatic rewriting. Improve first-response evidence and ensure bounded recovery shows the matching evidence or clearly reports that it was omitted. Choose one coverage expansion from measured task demand. The [roadmap](../ROADMAP.md) turns these priorities into scoped work, tests, stop conditions, and proposed evaluation gates.

## Reproduction notes

The following script rebuilds the pinned checkout and runs six primary search and recovery paths, a capped-query check, and the byte-preservation control. It was tested at the stated commit with rustc 1.95.0, Python 3.8 or newer, and ripgrep 16.0.0. Cargo dependencies must already be cached because the build uses `--offline`. The script creates isolated settings and data under temporary directories. The fixed-length temporary path keeps archive-pointer overhead consistent. It prints actual byte counts and checks that all commands succeed without stderr. The 14-scenario replay is separate and follows the recipe in [`evals/README.md`](../../evals/README.md).

```sh
(
set -eu
test "$(git rev-parse HEAD)" = 050cbe297d3bcbd8290de1449d60d6020fac2cd1
build_dir="$(mktemp -d /tmp/esuna-recovery-build.XXXXXX)"
probe_dir="$(mktemp -d /tmp/esuna-recovery.XXXXXX)"
cargo build --release --offline --locked --target-dir "$build_dir"
python3 - "$build_dir/release/esuna" "$probe_dir" <<'PY'
import os, re, subprocess, sys
from pathlib import Path

bin, directory = sys.argv[1:]
d = Path(directory)
env = dict(PATH=os.environ["PATH"], LC_ALL="C", HOME=str(d / "home"),
           XDG_CONFIG_HOME=str(d / "config"), XDG_DATA_HOME=str(d / "data"),
           ESUNA_RECALL_DIR=str(d / "r"))
(d / "events.log").write_text("".join(
    f"job completed auditrecord {i:04d} request " +
    ("LARK731 result cobaltviolet" if i == 1500 else "ORDINARY result amber") +
    " payload abcdefghijklmnopqrstuvwxyz0123456789\n"
    for i in range(1, 3001)), encoding="ascii")
target = b"1500:" + (d / "events.log").read_bytes().splitlines()[1499] + b"\n"
rg = ["rg", "--color=never", "--no-heading", "-n"]

def run(label, args, prior=0, extra=None):
    r = subprocess.run(args, cwd=d, env={**env, **(extra or {})}, capture_output=True)
    print(label, "status", r.returncode, "stdout", len(r.stdout),
          "stderr", len(r.stderr), "total", prior + len(r.stdout),
          "target", target in r.stdout)
    assert r.returncode == 0 and not r.stderr
    return r.stdout

broad = rg + ["auditrecord", "events.log"]
run("native broad", broad)
wrapped = run("wrapped broad", [bin, *broad])
key = re.search(rb'esuna query ([0-9a-f]{8})', wrapped)[1].decode()
query = [bin, "query", key, "LARK731", "--limit", "1", "--context", "0"]
run("indexed query", query, len(wrapped))
run("recall exact", [bin, "recall", key, "--grep", "LARK731"], len(wrapped))
run("recall full", [bin, "recall", key], len(wrapped))
run("native scoped", rg + ["LARK731", "events.log"])
assert target not in run("capped query", query + ["--max-bytes", "500"], len(wrapped))
(d / "binary.txt").write_bytes(b"before\xffafter\n")
for label, args, extra in (
    ("native binary", ["cat", "binary.txt"], {}),
    ("wrapped binary", [bin, "cat", "binary.txt"], {}),
    ("disabled binary", [bin, "cat", "binary.txt"], {"ESUNA_DISABLED": "1"}),
):
    print(run(label, args, extra=extra).hex(" "))
PY
)
```
