<p align="center">
  <img src="docs/readme/hero.webp" width="100%" alt="rust-guardrails: a hand-forged letter R inside a copper gear, on a shield between two highway guardrails">
</p>

<h1 align="center">rust-guardrails</h1>

<p align="center"><strong>Quality rules your coding agent cannot skip.</strong><br>
An agent skill that turns Rust best practices into checks that fail, not instructions an LLM may ignore.</p>

<p align="center">
  <a href="https://crates.io/crates/rust-guardrails"><img src="https://img.shields.io/crates/v/rust-guardrails?style=flat-square&color=e8590c&logo=rust&logoColor=white" alt="crates.io version"></a>
  <a href="https://github.com/enzodevs/rust-guardrails/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/enzodevs/rust-guardrails/ci.yml?branch=main&style=flat-square&label=CI" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2f3640?style=flat-square" alt="MIT license"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/rust-1.88%2B-b7410e?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.88+"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-4b5563?style=flat-square" alt="Linux and macOS">
  <img src="https://img.shields.io/badge/agent%20skill-SKILL.md-8b5cf6?style=flat-square" alt="Agent skill">
</p>

<p align="center">
  <a href="#-quick-start">Quick start</a> ·
  <a href="#-does-it-work">Results</a> ·
  <a href="#-what-setup-does">Setup</a> ·
  <a href="#-what-check-does">Check</a> ·
  <a href="#-audit--ratchet--enforce">Modes</a> ·
  <a href="#-what-it-stops">Threat model</a> ·
  <a href="#-how-it-is-built">Internals</a>
</p>

---

Agents write Rust that compiles, passes its tests and still ships `unwrap()` in
request handlers, swallowed errors, tests that pass by construction and
dependencies nobody uses. Telling them "don't" in a prompt works until it doesn't.
**rust-guardrails** makes the rules executable, in any Rust project: a plain
crate, a workspace or a framework app.

- 🦀 **Curated lints, enforced.** About 40 rustc and clippy lints, each with a
  reason and a source, merged into your `Cargo.toml` without touching what is there.
- 🚦 **One gate, everywhere.** The same `check.sh` runs in the pre-commit hook,
  the pre-push hook, CI and the agent's loop. Exit 0 means nothing is blocking.
- 🕵️ **Anti-cheat.** Lowering a lint, `#![allow(warnings)]`, `--cap-lints` in a
  cargo config or a loosened `clippy.toml` is reported as drift and blocks.
- 📈 **Brownfield-friendly.** Existing projects start in `audit`, lock in every
  check that reaches zero, and switch to `enforce` on their own.
- 🤖 **Built for agents.** Compact [TOON](https://github.com/toon-format/toon)
  output following [AXI](https://github.com/kunchenguid/axi), with sliceable
  findings so parallel agents can split a cleanup.

<p align="center">
  <img src="docs/readme/demo.gif" width="100%" alt="Demo: the gate blocks an unwrap, blocks again as drift when the agent adds an allow attribute to silence the lint, and passes once the parse error is propagated with ?">
</p>

## ⚡ Quick start

**1. Install the skill** where your agent looks for skills. With Claude Code:

```sh
git clone https://github.com/enzodevs/rust-guardrails ~/.claude/skills/rust-guardrails
```

Any agent that reads `SKILL.md` skills works the same way: clone it into that
agent's skills directory.

**2. Ask your agent**, inside a Rust project:

```text
Set up rust-guardrails in this project and make the gate pass.
```

**Or run it yourself.** It needs only a Rust toolchain, and no sudo:

```sh
cd my-rust-project
~/.claude/skills/rust-guardrails/scripts/setup.sh   # build once, install tools, configure, pick a mode
.rust-guardrails/check.sh                           # the gate: exit 0 = nothing blocking
```

Teammates and CI need nothing but the repo: `.rust-guardrails/install-tools.sh`
installs the exact `rust-guardrails` version from crates.io and the pinned tools.

## 📊 Does it work?

The same task (a REST API with Axum, SQLite, auth and 41 hidden acceptance checks)
was given to the same model, Claude Sonnet 5.5, three times with the skill and
three times without it. Each run was scored the same way: its own lint config
removed, then the shipped lint set plus `clippy::pedantic`.

| | Acceptance | Lint-set findings | Other pedantic |
|---|:---:|:---:|:---:|
| **With rust-guardrails** | 41/41 ×3 | **0 · 0 · 0** | 2 · 0 · 3 |
| Without | 41/41 ×3 | 6 · 8 · 10 | 4 · 5 · 7 |

Both sets got the behavior right. The runs without the skill also shipped
`expect` outside tests, `map_err(|_| …)` that drops the cause, and `let _ =` on
results that must be used; in the runs with it, none of that reached the final
code. It is a small sample (one task, three runs each), not a benchmark.

## 🧱 What setup does

| Piece | Effect |
|---|---|
| `[lints]` / `[workspace.lints]` | ~40 curated rustc and clippy lints, each with a reason and source ([`templates/lints.toml`](templates/lints.toml)) |
| `clippy.toml` | `unwrap`/`expect`/`panic` allowed in tests; `std::thread::sleep` banned in Tokio projects |
| `deny.toml` | RustSec advisories, permissive licenses only, no wildcard versions, crates.io only |
| `lefthook.yml` | pre-commit runs `check.sh fast`, pre-push runs `check.sh all` |
| `AGENTS.md` | a marked block appended or refreshed; the rest of the file is untouched |
| `generated` | directories where every Rust file has an `@generated` header (ORM entities, protobuf output) are excluded from findings |
| `.rust-guardrails/` | the `check.sh` and `install-tools.sh` shims, lint reference, `config.toml`, ast-grep rules directory |

Files the project already owns are kept and reported, never overwritten. Missing
lints are merged into an existing lints table in any TOML form (`[lints.clippy]`,
dotted `lints.clippy.x`, inline), and existing entries are never changed.

## 🚦 What check does

`fmt`, `clippy` on the whole workspace and all targets, lint **drift**, tests,
`cargo-deny`, `cargo-machete`, your project's ast-grep rules, and built-in rules
for code that compiles but is wrong for the resolved crate version (Axum 0.8
`/:id` routes, SQLite `fetch_one` on `… RETURNING`; each verified by a probe).

```text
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
findings[3]{lint,file,line,message}:
  unwrap_used,src/db.rs,42,used `unwrap()` on an `Option` value
  ...
by_lint[2]{lint,count,blocking}:
  unwrap_used,2,2
  ...
```

`check.sh findings --lint X` or `--path P` slices the last report without
rebuilding, which is how parallel agents split a brownfield cleanup. Filters
change what is shown, never the verdict or the exit code.

## 🔁 Audit → ratchet → enforce

The mode is measured, not guessed.

- **`enforce`**: setup found zero findings, so every finding blocks.
- **`audit`**: everything is reported. Only compile errors, failing tests,
  drift and ratcheted checks block.
- **`check.sh ratchet`**: locks in every check that reached zero. At zero
  overall, the project switches to `enforce`.

Once a project reaches `enforce`, run `check.sh all --require-mode enforce` in
CI so flipping the mode back fails.

## 🛡 What it stops

The gate stops the common ways an agent makes a check pass without fixing the code.

<details>
<summary><strong>The full list</strong></summary>

- **Manifests**: lowered or removed lints (checked per section, so a clippy lint
  in `[lints.rust]` does not count, and `unwrap-used` is `unwrap_used`), allowed
  lint groups, positive-priority `allow` overrides.
- **Source**: `allow`/`expect` of `warnings`, lint groups or `allow_attributes`
  anywhere, including `cfg_attr` and macro input; module-wide `#![allow]` or
  `#![expect]` of a shipped lint (clippy's `allow_attributes` ignores inner
  attributes); `cfg`, `cfg_attr` or `cfg_select!` on `clippy`; `ast-grep-ignore`.
  Every file cargo compiled is scanned (from its dep-info, so `#[path]`,
  `include!` and gitignored files count), not only the files git lists.
  Cargo packages that are not workspace members, such as vendored crates or
  tools copied into the repo, are skipped.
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

</details>

> **Limits:** it cannot stop an agent from editing `.rust-guardrails/config.toml`
> (mode, generated paths, exceptions) or the shims. Every report prints the mode,
> exception count and generated globs, so keep those files in code review, for
> example with a CODEOWNERS entry for `.rust-guardrails/`.

## 🧬 Mutation testing

`check.sh mutants` runs [cargo-mutants](https://mutants.rs) on the Rust lines
changed since `--base` (default `HEAD`, plus untracked files). It catches tests
that pass by construction, which no lint can see. Measured on a 21k-line project,
each mutant takes about 3.5 s and 0.5 GB, one at a time. A small change takes
under a minute; the whole project (3,315 mutants) takes about 3 hours. It is
advisory and not part of `all`, the hooks or CI.

## 🔧 How it is built

One Rust binary, `rust-guardrails` (`setup`, `check`, `install-tools`), with
every template compiled in:

- Manifests and configs are read and edited with a real TOML parser
  ([`toml_edit`](https://crates.io/crates/toml_edit)), which keeps comments.
- Source attributes are read with a tokenizer
  ([`proc-macro2`](https://crates.io/crates/proc-macro2)), not regexes.
- Tool output is read as JSON.
- The shipped lint set lives in the binary, so editing a project file cannot shrink it.

The skill's `scripts/setup.sh` builds the binary once per version, in about 15
seconds, into `~/.local/share/rust-guardrails/bin/.store/rust-guardrails-<version>/`.
Each project's `.rust-guardrails/check.sh` runs exactly that version. On a
machine without it, `install-tools.sh` installs it with
`cargo install --locked rust-guardrails@<version>`.

`install-tools.sh` pins lefthook, cargo-deny, cargo-machete, cargo-nextest,
ast-grep and cargo-mutants to official GitHub release binaries, verifies SHA-256
before unpacking, and installs to `~/.local/share/rust-guardrails/bin`.

- Pins are at least 7 days old when chosen.
- Each binary must run `--version` before it is installed.
- Without a prebuilt binary for the platform (cargo-deny on Intel macOS,
  cargo-mutants on ARM), it falls back to `cargo install --locked`. That
  verifies crate checksums against the crates.io index instead of a pinned hash.

Every lint and rule is traced to where it came from (Microsoft's Pragmatic Rust
Guidelines, Google's Rust style guide, clippy docs and field lessons) in
[`references/sources.md`](references/sources.md).

## 🛠 Develop

```sh
cargo test                   # unit tests: TOON, lint parsing and merging, attribute scanner, config
tests/run.sh                 # end-to-end self-test in throwaway projects
cargo clippy --all-targets   # the crate passes its own lint set
shellcheck scripts/*.sh templates/*.sh tests/*.sh
```

Contributions are welcome, especially false positives and bypasses: see
[CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## 📄 License

[MIT](LICENSE)
