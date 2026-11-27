# Contributing

Thanks for helping. Bug reports with a reproduction are the most useful
contribution, especially false positives (the gate blocks good code) and bypasses
(bad code passes).

## Before you open a pull request

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings   # the crate passes its own lint set
cargo test                                  # unit tests
tests/run.sh                                # end-to-end tests in throwaway projects
shellcheck scripts/*.sh templates/*.sh tests/*.sh
```

CI runs the same on Linux and macOS.

## Rules for changes

- **Every new check needs a test.** A new drift check needs a `bypass` case in
  `tests/run.sh` that fails without it. A new lint needs a reason and a source in
  `templates/lints.toml`.
- **Built-in ast-grep rules need a probe.** Show that the flagged code compiles
  and is wrong for the crate version the rule's `# requires:` line names. Add the
  probe to the rule's comment and fixture lines to `tests/fixtures/rules.rs`.
- **Stay framework-agnostic.** No special cases for one framework in the binary
  or the skill text.
- **Keep the output stable.** Agents parse the TOON output; a renamed field or
  step is a breaking change.

## Releases

Maintainers bump the version in `Cargo.toml`, update `CHANGELOG.md`, tag
`vX.Y.Z`, and run `cargo publish`.
