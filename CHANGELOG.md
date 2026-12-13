# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `esuna records` reads JSON and JSONL records with RFC 6901 selection, typed filters, stable `esuna.records.v1` output, and bounded pagination.
- `esuna diagnostics` normalizes Cargo, Ruff, and ESLint output as `esuna.diagnostics.v1` with whole finding rows and repeat counts.
- `esuna doctor --json --check` reports configuration-only host readiness. `esuna init` validates all selected targets before per-file atomic writes, refuses symlink targets, and protects custom OpenCode plugins.
- Verified release packages and SHA-256 files for Linux x86_64 and aarch64 and macOS x86_64 and aarch64. No v1.0.0 tag or release has been created.
- Apache-2.0 `LICENSE`, crate metadata, and an MSRV of 1.80.
- CI gate for fmt, clippy, tests, `filters test`, and `eval`, plus a tag-triggered package and publish workflow.

### Compatibility

- New explicit command names `records` and `diagnostics` supersede the generic tool wrapping fallback for those first words. Upgrade before using them in scripts.
- See the [v1 compatibility guide](docs/COMPATIBILITY.md) for output schemas, exit behavior, upgrade guidance, and package verification.
