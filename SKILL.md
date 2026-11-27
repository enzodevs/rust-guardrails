---
name: rust-guardrails
description: Make a Rust project agent-ready with enforced quality gates instead of prompt rules. Use when starting, joining, auditing or finishing work in any Rust project (plain crate, workspace, Axum, Loco), when asked to set up lints, clippy, cargo-deny or git hooks for Rust, or before declaring Rust work done.
---

# rust-guardrails

Rules an agent only reads are suggestions. This skill turns them into checks
that fail: curated clippy lints in `Cargo.toml`, `cargo-deny`, `cargo-machete`,
tests, and a lint-drift check, behind one command with compact TOON output.

## 1. Set up (once per project, safe to rerun)

From the project root, run this skill's script:

```sh
<this-skill-dir>/scripts/setup.sh
```

It installs pinned, checksum-verified tools without sudo, writes
`[lints]`/`[workspace.lints]`, `clippy.toml`, `deny.toml`, `lefthook.yml`,
`.rust-guardrails/`, and a marked block in `AGENTS.md`. Existing project files
are never overwritten: it reports `kept` and you merge by hand when needed.

It measures the project and picks the mode itself:

- `mode: enforce`: zero findings. Every finding blocks from now on.
- `mode: audit`: existing debt. Findings are reported; only compile errors,
  failing tests, lint drift and lints listed in `enforced` block.

Read the `actions` table. A `note` row about CI means CI does not call
`check.sh`; local and CI results can diverge until it does (`setup.sh --ci`
writes a workflow that does).

## 2. Work loop

- While iterating: `.rust-guardrails/check.sh fast` (fmt, clippy, drift).
- Before saying done: `.rust-guardrails/check.sh` (adds tests, deny, machete,
  ast-grep). Exit 0 means no blocking findings. Fix the cause, not the lint.
- One slice of the last report, no rebuild:
  `check.sh findings --lint <lint>` or `--path <dir>`.

## 3. Brownfield: audit, fix, ratchet

1. `check.sh` once; read `by_lint` to size the work.
2. Fix one lint (or one directory) per batch. With several agents, give each a
   disjoint slice from `check.sh findings --lint X` or `--path P` so edits do
   not collide.
3. After each batch: `setup.sh --ratchet`. Every lint at zero joins `enforced`
   and blocks regressions; with nothing left the project switches to enforce.

## 4. Never

- Lower, remove or `allow` a lint in `[lints]`, or edit `.rust-guardrails/lints.toml`.
  The drift check fails on it. A lint that is wrong for this project goes in
  `exceptions = ["lint: reason"]` in `.rust-guardrails/config.toml`, and you tell
  the user.
- Use `#[allow(...)]`. Use `#[expect(lint, reason = "...")]`, where the reason
  states the invariant that makes it safe ("index checked by len() above"), not
  "needed" or "fix later".
- Edit paths listed in `generated` (for example Loco's `src/models/_entities/`).
  Regenerate them.
- Skip hooks (`git commit --no-verify`) or edit `lefthook.yml` to pass a commit.

## 5. Judgment the tools cannot check

Apply these while writing; review your diff against them before finishing.

- **Look up the API you call.** Your memory of a crate can be several versions
  old. Check the version in `Cargo.lock` and read that version's docs
  (docs.rs/<crate>/<version>, or `cargo doc --open`). Axum 0.8 routes are
  `/{id}`, not `/:id`.
- **Use the framework's batteries.** In Loco, ORM, queue, mailer, storage,
  cache and auth already exist; read the project's Loco skill before adding a crate.
- **Ownership over clones.** Borrow (`&str`, `&[T]`, `&T`) before cloning;
  `Arc<Mutex<_>>` is for shared mutable state across tasks, not for silencing
  the borrow checker.
- **Errors keep their cause.** Libraries: a `thiserror` enum. Applications:
  `anyhow` with `.context("what was being done")`. Never `map_err(|_| ...)`.
- **Async does not block.** CPU-heavy or blocking work goes to
  `tokio::task::spawn_blocking`; never hold a std lock across `.await`.
- **Types carry meaning.** Newtypes for IDs and units; enums instead of bool
  flags; named fields instead of tuples.
- **One path per item.** Do not re-export a type under a second public path to
  keep old imports working after a refactor; update the imports (MS M-SINGLE-ITEM-PATH).
- **Tests assert behavior.** A test that restates a constant or mirrors the
  implementation passes by construction (MS M-TAUTOLOGICAL-TESTS). Test
  properties, edge cases and error paths.
- **Rust-shaped code.** When porting, keep the domain logic and drop the source
  language's idioms: no getters/setters for everything, no `throw_if_null`, no
  class hierarchies through traits (MS M-RUST-SHAPED).
- **Docs describe the end state.** No design diaries or "rules I followed"
  tables in docs or comments (MS M-NO-META-DESIGN-DOCUMENTATION).

Sources and the reasoning behind each lint: `references/sources.md` and
`templates/lints.toml`.
