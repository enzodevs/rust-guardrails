# Changelog

All notable changes to this project. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [0.3.1] - 2026-11-27

### Fixed

- `setup` completes a workspace member's own `[lints]` table. Before, a member
  that does not inherit `[workspace.lints]` was left short and drift blocked it
  (found on casey/just).
- The `axum-path-syntax` rule message covers newer axum, where `/:id` is matched
  as literal text instead of panicking.

## [0.3.0] - 2026-11-27

The gate is now one Rust binary (`setup`, `check`, `install-tools`), published on
crates.io. The shell and jq scripts are gone.

### Added

- Drift checks read manifests and cargo config as TOML and source attributes with
  a tokenizer. They catch lints moved to the wrong section, attributes built by
  macros, module-wide `#![allow]`/`#![expect]` of shipped lints, `cfg_select!` on
  clippy, escaped or included rustflags, compiler wrappers, `CARGO_ALIAS_*`, and
  `clippy.toml` keys that loosen a shipped lint.
- Every file cargo compiled is scanned, from its dep-info, so `#[path]`,
  `include!` and gitignored files count.
- In enforce mode, a missing `deny.toml` or any step that did not run blocks.
- `generated` paths are detected from `@generated` headers, for any framework.
- `install-tools.sh` installs the exact `rust-guardrails` version from crates.io
  on a machine without it.
- CI on Linux and macOS.

### Changed

- Packages that are not workspace members (vendored crates, tools copied into the
  repo) are not scanned.
- Minimum Rust version: 1.88.

## [0.2.0] - 2026-11-27

### Added

- `check.sh mutants`: advisory mutation testing of changed lines.
- Built-in ast-grep rules, turned on by the crate versions in `Cargo.lock`
  (Axum 0.8 path syntax, SQLite `fetch_one` on `RETURNING`).

### Changed

- `elided_lifetimes_in_paths` is allowed: style only, no autofix.
- Drift bypasses found in review are closed, and files the project owns are
  never overwritten.

## [0.1.0] - 2026-11-27

First version: curated lints, drift checks, cargo-deny, cargo-machete, lefthook
hooks, an `AGENTS.md` block and TOON output, as shell scripts.

[0.3.1]: https://github.com/enzodevs/rust-guardrails/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/enzodevs/rust-guardrails/releases/tag/v0.3.0
[0.2.0]: https://github.com/enzodevs/rust-guardrails/commit/55d8808
[0.1.0]: https://github.com/enzodevs/rust-guardrails/commit/95ef1ba
