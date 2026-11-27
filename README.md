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
| `.rust-guardrails/` | `check.sh`, `install-tools.sh`, lint set copy, `config.toml`, ast-grep rules dir |

Project-owned files that already exist are kept and reported, never overwritten.

**Mode is measured, not guessed.** Zero findings: `enforce` (every finding
blocks). Otherwise `audit`: everything is reported, only compile errors, failing
tests, lint drift and ratcheted lints block. `setup.sh --ratchet` locks in every
lint that reached zero; at zero overall the project switches to `enforce`.

## What check does

`fmt`, `clippy` (whole workspace, all targets), lint **drift** (fails if a
shipped lint was lowered, removed or excepted without a reason), tests,
`cargo-deny`, `cargo-machete`, and project ast-grep rules. Output is
[TOON](https://github.com/toon-format/toon) following
[AXI](https://github.com/kunchenguid/axi):

```
check: fail
mode: enforce
steps[7]{step,status,note}:
  fmt,pass,""
  clippy,fail,""
  ...
summary: 3 findings, 3 blocking, showing 3
findings[3]{lint,file,line,message}:
  unwrap_used,src/db.rs,42,used `unwrap()` on an `Option` value
  ...
by_lint[2]{lint,count,blocking}:
  unwrap_used,2,2
  ...
```

`check.sh findings --lint X | --path P` slices the last report without rebuilding,
which is how parallel agents split a brownfield cleanup.

## Tools

`install-tools.sh` pins jq, lefthook, cargo-deny, cargo-machete, cargo-nextest
and ast-grep to official GitHub release binaries, verifies SHA-256 before
unpacking, and installs to `~/.local/share/rust-guardrails/bin`. Pins are at
least 7 days old when chosen. Without a prebuilt binary for the platform it
falls back to `cargo install --locked`.

## Develop

```sh
tests/run.sh        # end-to-end self-test in throwaway projects (~5 s warm)
shellcheck scripts/*.sh tests/*.sh
```

## License

MIT
