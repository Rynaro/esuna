# Esuna development skills

PRs #6–16 expanded Esuna from byte-preserving compaction and matched local outcome checks through focused search, bounded archive recovery, page sessions, and the 0.15.0 structured output and setup commands. The [roadmap](../docs/ROADMAP.md) and [evaluation results](../evals/OUTCOMES.md) record the evidence and remaining release gates. These six procedures carry the test lessons into the next feature work.

## Choose a procedure

| Procedure | Roadmap | Try asking |
|---|---|---|
| [Feature criteria](magicite/esuna-feature-criteria.egr.md) | #17–25 | “Map issue #18’s EARS acceptance IDs to regression tests.” |
| [Pipeline parity](magicite/esuna-pipeline-parity.egr.md) | #18, #23 | “Check whether the rewritten FIFO command emits its first line before the writer closes.” |
| [Filter evidence](magicite/esuna-filter-evidence.egr.md) | Search and filtering | “Compare the filtered rows with the full result and archive recovery.” |
| [Recovery contracts](magicite/esuna-recovery-contracts.egr.md) | #20, #21 | “Check duplicate JSON keys in records and concatenated gzip members in recall.” |
| [Host lifecycle](magicite/esuna-host-lifecycle.egr.md) | #19, #22 | “Verify hook setup and removal preserve existing settings.” |
| [Local comparison](magicite/esuna-local-comparison.egr.md) | #24, #25 | “Compare both local arms at the same output cap and report missed evidence.” |

## Example workflow

For [issue #18](https://github.com/Rynaro/esuna/issues/18), AC-PIPE-01 checks that the first output line arrives while the writer is still open. Use pipeline parity to compare the rewritten hook path with native shell behavior, then record the command and result against that criterion. The release assessment remains on hold until P0 and P1 evidence in the [readiness tracker](https://github.com/Rynaro/esuna/issues/17) is complete.

## Local use

Read the numbered `Procedure` in a skill directly when working in this repository. Run the checker from the repository root to validate Engram format, body digests, and procedure structure.

```sh
.magicite/venv/bin/magicite --version
.magicite/venv/bin/python -B scripts/check_magicite_skills.py
```

The engrams are unregistered and pending approval, so use them directly. Reading and checking them requires no custody service. For a fresh checkout, create an environment with Python 3.12 and install the pinned Magicite source.

```sh
magicite_python=$(python3.12 -c 'import os, sys; print(os.path.realpath(sys.executable))')
"$magicite_python" -m venv --symlinks .magicite/venv
.magicite/venv/bin/python -m pip install 'git+https://github.com/Rynaro/magicite.git@38c3a82583abf9806de764f89ac0099ad690933a'
```

When editing an Engram, recompute both `routing.body_digest` and `origin.content_hashes.body_sha256` over Magicite’s LF-normalized body, beginning after the closing front-matter delimiter and including the final newline. Run the checker again before handing off the change.
