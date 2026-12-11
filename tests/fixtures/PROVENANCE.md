# Fixture provenance

Large fixtures added for failure-first budgeting. Existing fixtures in this directory were already in the tree; this file records only the captures added with the budget work.

| File | Origin | Tool | Date |
|------|--------|------|------|
| `grep-large.txt` | captured | ripgrep 15.2.0 (`rg -n -H "fn " big.rs`, 5000 matches) | 2026-12-11 |
| `git-diff-large.txt` | captured | git 2.54.0 (`git -c color.ui=false diff`, 3 files × 1000 additions) | 2026-12-11 |
| `cargo-build-repeat-warnings.txt` | captured | cargo 1.95.0 / rustc 1.95.0 (`cargo build --offline --color never`, stderr, 40 `unused variable: x` warnings) | 2026-12-11 |

Savings numbers in the README are not taken from these captures.
