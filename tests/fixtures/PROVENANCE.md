# Fixture provenance

Large fixtures added for failure-first budgeting. Existing fixtures in this directory were already in the tree; this file records only the captures added with the budget work.

| File | Origin | Tool | Date |
|------|--------|------|------|
| `grep-large.txt` | captured | ripgrep 15.2.0 (`rg -n -H "fn " big.rs`, 5000 matches) | 2026-12-11 |
| `git-diff-large.txt` | captured | git 2.54.0 (`git -c color.ui=false diff`, 3 files × 1000 additions) | 2026-12-11 |
| `cargo-build-repeat-warnings.txt` | captured | cargo 1.95.0 / rustc 1.95.0 (`cargo build --offline --color never`, stderr, 40 `unused variable: x` warnings) | 2026-12-11 |

Savings numbers in the README are not taken from these captures.

# --- 7c ---

Language-toolchain fixtures. Synthetic, shaped like the tool's failure output. Not captured from a local run.

| File | Origin | Tool | Date |
|------|--------|------|------|
| `cargo-nextest-fail.txt`, `cargo-nextest-ok.txt` | synthetic | cargo nextest | 2026-12-12 |
| `rspec-fail.txt`, `rspec-ok.txt` | synthetic | rspec | 2026-12-12 |
| `rubocop-offenses.txt`, `rubocop-ok.txt` | synthetic | rubocop (200 offense lines) | 2026-12-12 |
| `rails-test-fail.txt`, `rails-test-ok.txt` | synthetic | rails test | 2026-12-12 |
| `bundle-conflict.txt`, `bundle-ok.txt` | synthetic | bundle install (150 `Using` lines on success) | 2026-12-12 |
| `jest-fail.txt`, `jest-ok.txt` | synthetic | jest | 2026-12-12 |
| `go-vet-fail.txt`, `go-vet-ok.txt` | synthetic | go vet | 2026-12-12 |
| `tsc-fail.txt`, `tsc-ok.txt` | synthetic | tsc | 2026-12-12 |
| `pytest-ra.txt` | synthetic | pytest -ra | 2026-12-12 |
| `npm-audit-fail.txt`, `npm-install-ok.txt` | synthetic | npm audit / npm install | 2026-12-12 |

# --- 7b ---

Container and infrastructure fixtures. The Docker daemon was not running (client 29.8.0) and kubectl 1.36.1 had no context, so these are hand-authored from the documented BuildKit, Docker CLI, kubectl, and Terraform text formats. They do not back README savings numbers.

| File | Origin | Tool | Date |
|------|--------|------|------|
| `docker-build-fail.txt` | hand-authored | Docker BuildKit progress (client 29.8.0; daemon unavailable) | 2026-12-12 |
| `docker-ps.txt` | hand-authored | `docker ps` table (client 29.8.0; daemon unavailable) | 2026-12-12 |
| `docker-logs.txt` | hand-authored | `docker logs` (client 29.8.0; daemon unavailable) | 2026-12-12 |
| `docker-compose-fail.txt` | hand-authored | `docker compose up` (client 29.8.0; daemon unavailable) | 2026-12-12 |
| `kubectl-get.txt` | hand-authored | `kubectl get pods` (client v1.36.1; no cluster) | 2026-12-12 |
| `kubectl-describe.txt` | hand-authored | `kubectl describe pod` CrashLoopBackOff (client v1.36.1; no cluster) | 2026-12-12 |
| `kubectl-logs.txt` | hand-authored | `kubectl logs` (client v1.36.1; no cluster) | 2026-12-12 |
| `kubectl-apply-fail.txt` | hand-authored | `kubectl apply` server error (client v1.36.1; no cluster) | 2026-12-12 |
| `terraform-plan.txt` | hand-authored | Terraform plan text (terraform not installed) | 2026-12-12 |
| `terraform-init.txt` | hand-authored | Terraform init text (terraform not installed) | 2026-12-12 |

# --- 7a ---

Hand-authored fixtures below are synthetic output shapes. They do not back any README savings number.

| File | Origin | Tool | Date |
|------|--------|------|------|
| `git-commit-ok.txt` | hand-authored | git 2.54.0 (commit summary shape) | 2026-12-12 |
| `git-commit-fail.txt` | hand-authored | git 2.54.0 (nothing-to-commit and hook shape) | 2026-12-12 |
| `git-push-rejected.txt` | hand-authored | git 2.54.0 (rejected push shape) | 2026-12-12 |
| `ls-ok.txt` | hand-authored | macOS ls (short listing shape) | 2026-12-12 |
| `find-ok.txt` | hand-authored | macOS find (one path per line) | 2026-12-12 |
| `tree-ok.txt` | hand-authored | tree (summary shape) | 2026-12-12 |
| `cat-fail.txt` | hand-authored | macOS cat (missing-file shape) | 2026-12-12 |
