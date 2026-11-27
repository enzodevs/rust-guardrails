# rust-guardrails

An agent skill that makes any Rust project agent-ready: quality rules become
checks that fail, not instructions an LLM may skip. Works for plain crates,
workspaces and framework apps alike. Linux and macOS; needs only a Rust toolchain, no sudo.

```sh
cd my-rust-project
~/path/to/rust-guardrails/scripts/setup.sh   # build once, install tools, configure, pick mode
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
| `generated` | directories where every Rust file has an `@generated` header (ORM entities, protobuf output) are excluded from findings |
| `.rust-guardrails/` | `check.sh` and `install-tools.sh` (shims for the pinned `rust-guardrails` binary), lint reference and paste-ready blocks, `config.toml`, ast-grep rules dir |

Project-owned files that already exist are kept and reported, never overwritten.
Missing lints are merged into an existing lints table in any TOML form
(`[lints.clippy]`, dotted `lints.clippy.x`, inline); existing entries are never changed.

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

- **Manifests**: lowered or removed lints (checked per section, so a clippy lint
  in `[lints.rust]` does not count, and `unwrap-used` is `unwrap_used`), allowed
  lint groups, positive-priority `allow` overrides.
- **Source**: `allow`/`expect` of `warnings`, lint groups or `allow_attributes`
  anywhere, including `cfg_attr` and macro input; module-wide `#![allow]` or
  `#![expect]` of a shipped lint (clippy's `allow_attributes` ignores inner
  attributes); `cfg`, `cfg_attr` or `cfg_select!` on `clippy`; `ast-grep-ignore`.
  Every file cargo compiled is scanned (from its dep-info, so `#[path]`,
  `include!` and gitignored files count), not only the files git lists.
- **Cargo config and env**, read as TOML: `-A`/`--allow`/`--cap-lints`/`@file`
  rustflags anywhere, `include`, compiler wrappers other than sccache,
  `build.rustc`, `[env]` compiler or clippy variables, and aliases or
  `CARGO_ALIAS_*` that replace `clippy`, `fmt`, `test` and the other gate commands.
- **clippy.toml** keys that loosen a shipped lint (`max-fn-params-bools` and
  the like), in every clippy.toml a member reads.
- **Policy**: over-broad `generated` globs (each matched file needs an
  `@generated` header in its first ten lines), exceptions without reasons, a
  malformed config, and, in enforce mode, a missing `deny.toml` or any step that
  did not run.

It cannot stop an agent from editing `.rust-guardrails/config.toml` (mode,
generated, exceptions) or the shims in `.rust-guardrails/`. Every report prints
mode, exception count and generated globs, and those files belong in code
review (for example a CODEOWNERS entry for `.rust-guardrails/`). Once a project
reaches enforce, run `check.sh all --require-mode enforce` in CI so flipping
the mode back fails.

## How it is built

One Rust binary, `rust-guardrails` (`setup`, `check`, `install-tools`), with
every template compiled in. Manifests and configs are read with a real TOML
parser (`toml_edit`, which also edits them without losing comments), source
attributes with a tokenizer (`proc-macro2`), and tool output as JSON
(`serde_json`). The shipped lint set lives in the binary, so editing a project
file cannot shrink it.

`scripts/setup.sh` builds the binary from this skill on first use (about 15
seconds, once per version and source) into
`~/.local/share/rust-guardrails/bin/.store/rust-guardrails-<version>/`. Each
project's `.rust-guardrails/check.sh` runs exactly that version. The binary
is not published yet, so a machine without it (a teammate, CI) gets it by
running the skill's `setup.sh` once; `install-tools.sh` downloads nothing for
it and says so. The CI template therefore needs that step until a release
exists (planned: a checksummed download, like the other tools).

## Tools

`install-tools.sh` pins lefthook, cargo-deny, cargo-machete, cargo-nextest,
ast-grep and cargo-mutants to official GitHub release binaries, verifies SHA-256
before unpacking, and installs to `~/.local/share/rust-guardrails/bin`. Pins are
at least 7 days old when chosen, and each binary must run `--version` before it
is installed. Without a prebuilt binary for the platform (cargo-deny on Intel
macOS, cargo-mutants on ARM) it falls back to `cargo install --locked`, which
verifies crate checksums against the crates.io index instead of a pinned hash.

## Develop

```sh
cargo test          # unit tests: TOON, lint parsing and merging, attribute scanner, config
tests/run.sh        # end-to-end self-test in throwaway projects
cargo clippy --all-targets   # the crate passes its own lint set
shellcheck scripts/*.sh templates/*.sh tests/*.sh
```

## License

MIT
