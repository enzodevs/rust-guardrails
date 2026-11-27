<!-- rust-guardrails:start -->
## Quality gate (rust-guardrails)

Run `.rust-guardrails/check.sh` before you say a task is done, and fix every
blocking finding. `check.sh fast` (fmt + clippy) is enough while iterating.

- Lints live in `Cargo.toml` `[lints]`. Do not lower or remove them. For a
  justified local exception write `#[expect(clippy::lint, reason = "why")]`;
  `#[allow]` is rejected.
- Never edit paths listed under `generated` in `.rust-guardrails/config.toml`;
  regenerate them instead.
- `check.sh findings --lint <lint>` or `--path <dir>` lists one slice of the
  last report without rebuilding.
<!-- rust-guardrails:end -->
