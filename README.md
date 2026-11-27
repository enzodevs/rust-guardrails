# rust-guardrails

An agent skill that makes any Rust project agent-ready: quality rules become
checks that fail, not instructions an LLM may skip. Works for plain crates,
workspaces, Axum and Loco apps. Linux and macOS, bash 3.2+, no sudo.

```sh
cd my-rust-project
~/path/to/rust-guardrails/scripts/setup.sh   # install tools, configure, pick mode
.rust-guardrails/check.sh                    # the gate: exit 0 = nothing blocking
```

## What setup does

| Piece | Effect |
|---|---|
| `[lints]` / `[workspace.lints]` | ~40 curated rustc/clippy lints, each with a reason and source (`templates/lints.toml`) |
| `clippy.toml` | unwrap/expect/panic allowed in tests; `std::thread::sleep` banned in Tokio projects |
| `deny.toml` | RustSec advisories, permissive licenses only, no wildcard versions, crates.io only |
| `lefthook.yml` | pre-commit `check.sh fast`, pre-push `check.sh all` |
| `AGENTS.md` | a marked block appended or refreshed; the rest of the file is untouched |
| `.rust-guardrails/` | `check.sh`, `install-tools.sh`, `toon.jq`, lint reference and paste-ready blocks, `config.toml`, ast-grep rules dir |

Project-owned files that already exist are kept and reported, never overwritten.

**Mode is measured, not guessed.** Zero findings: `enforce` (every finding
blocks). Otherwise `audit`: everything is reported, only compile errors, failing
tests, lint drift and ratcheted checks block. Ratcheting locks in every
check that reached zero (`check.sh ratchet`); at zero overall the project
switches to `enforce`.

## What check does

`fmt`, `clippy` (whole workspace, all targets), lint **drift** (fails if a
shipped lint was lowered, removed or excepted without a reason), tests,
`cargo-deny`, `cargo-machete`, project ast-grep rules, and builtin rules for
code that compiles but is wrong for the resolved crate version (Axum 0.8
`/:id` routes, SQLite `fetch_one` on `... RETURNING`; each verified by a probe). Output is
[TOON](https://github.com/toon-format/toon) following
[AXI](https://github.com/kunchenguid/axi):

```
check: fail
source: all
mode: enforce
exceptions: 0
generated: []
steps[7]{step,status,note}:
  fmt,pass,""
  clippy,fail,""
  drift,pass,""
  ...
total: 3
blocking: 3
shown: 3
findings[3]{lint,file,line,message}:
  unwrap_used,src/db.rs,42,used `unwrap()` on an `Option` value
  ...
by_lint[2]{lint,count,blocking}:
  unwrap_used,2,2
  ...
help[2]{hint}:
  ...
```

`check.sh findings --lint X | --path P` slices the last report without rebuilding,
which is how parallel agents split a brownfield cleanup. Filters change what is
shown, never the verdict or the exit code.

## Mutation testing

`check.sh mutants` runs cargo-mutants on the Rust lines changed since `--base`
(default `HEAD`, plus untracked files). It catches tests that pass by
construction, which no lint can see. Measured on a 21k-line project: about
3.5 s and 0.5 GB per mutant, one at a time; a small change is under a minute,
the whole project (3,315 mutants) about 3 hours. It is advisory and not part
of `all`, the hooks or CI.

## Threat model

The gate stops the common ways an agent makes a check pass without fixing code:
lowered or removed lints, allowed lint groups, positive-priority `allow`
overrides, `#![allow(warnings)]`, `allow(clippy::allow_attributes)`,
`cfg(not(clippy))`, `-A`/`--cap-lints` rustflags in env or `.cargo/config.toml`,
over-broad `generated` globs, and exceptions without reasons. It cannot stop an
agent from editing `.rust-guardrails/config.toml` (mode, generated, exceptions)
or `check.sh` itself. Every report prints mode, exception count and generated
globs, and those files belong in code review (for example a CODEOWNERS entry
for `.rust-guardrails/`). Once a project reaches enforce, run
`check.sh all --require-mode enforce` in CI so flipping the mode back fails.
A `generated` glob may only match files with an `@generated` header in their
first ten lines.

## Tools

`install-tools.sh` pins jq, lefthook, cargo-deny, cargo-machete, cargo-nextest
and ast-grep to official GitHub release binaries, verifies SHA-256 before
unpacking, and installs to `~/.local/share/rust-guardrails/bin`. Pins are at
least 7 days old when chosen, and each binary must run `--version` before it is
installed. Without a prebuilt binary for the platform (today: cargo-deny on
Intel macOS) it falls back to `cargo install --locked`, which verifies crate
checksums against the crates.io index instead of a pinned hash.

## Develop

```sh
tests/run.sh        # end-to-end self-test in throwaway projects
shellcheck scripts/*.sh tests/*.sh
```

## License

MIT
