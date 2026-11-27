# Sources

What each source contributed, so a rule can be traced back and re-evaluated.

## Microsoft Pragmatic Rust Guidelines (MIT)

https://microsoft.github.io/rust-guidelines/ (single file for agents:
https://microsoft.github.io/rust-guidelines/agents/all.txt)

The AI chapter names the mistakes agents make most in Rust:

- **M-DESIGN-FOR-AI**: idiomatic APIs, thorough docs and examples help agents
  more than anything agent-specific; the compiler compensates for missing understanding.
- **M-SINGLE-ITEM-PATH**: agents re-export items under several paths while
  refactoring instead of redesigning.
- **M-NO-META-DESIGN-DOCUMENTATION**: agents write design diaries and
  "guidelines applied" tables into user-facing docs.
- **M-TAUTOLOGICAL-TESTS**: agents write tests that pass by construction.
- **M-RUST-SHAPED**: ported code must not copy the source language's technical constructs.

Also used: M-LINT-OVERRIDE-EXPECT (`#[expect]` over `#[allow]`), M-PANIC-IS-STOP,
M-APP-ERROR, M-UNSAFE, M-NO-GLOB-REEXPORTS.

## Google Rust Style Guide

https://google.github.io/styleguide/rustguide.html

Used: prefer borrows over deep copies, avoid `Rc`/`Arc` juggling, no glob
imports, enum over bool in APIs, newtypes over aliases, named fields over tuples.

Not used: rules tagged [chrome] or [Fuchsia], such as "don't use async/.await",
"don't start threads through std" and `fuchsia_sync::Mutex`. They encode
Google's internal infrastructure and would forbid Tokio and Axum.

## Rust API Guidelines

https://rust-lang.github.io/api-guidelines/checklist.html

Basis for the judgment rules on naming, conversions and error types.

## Embark Studios standard lints

https://github.com/EmbarkStudios/rust-ecosystem/blob/main/lints.toml

The most widely copied curated clippy set. Several lints come from it (exit,
mem_forget, string_add, implicit_clone, match_wildcard_for_single_variants).
Embark ships them as `rustflags`; this skill uses the `[lints]` table
(Cargo 1.74+), which applies to every build and is visible in review.

## Agent ergonomics

- **AXI** (Agent eXperience Interface): https://github.com/kunchenguid/axi.
  `check.sh` follows it: TOON on stdout, progress on stderr, exit codes
  0/1/2, pre-computed totals, explicit empty states, strict flags, truncation
  with totals, and next-step hints.
- **TOON**: https://github.com/toon-format/toon. Findings are uniform rows,
  TOON's best case. The encoder in `src/toon.rs` follows spec §7 quoting and
  escaping and is covered by its unit tests.

## Field lessons

- **Framework starters** often lint differently locally and in CI (one starter
  asks agents for `clippy -D warnings` while its CI runs `pedantic` + `nursery`),
  and a fresh app can fail CI on generated ORM code. Hence one gate for local
  and CI, and `generated` paths detected from `@generated` headers.
- **cargo-nextest** runs each test in its own process. Suites that rely on
  in-process `serial_test` and a shared SQLite database fail under it,
  while `cargo test` passes. Hence `test_runner = "cargo"` by default.
