<!-- rust-guardrails:start -->
## Quality gate (rust-guardrails)

Run `.rust-guardrails/check.sh` before you say a task is done, and fix every
blocking finding. `check.sh fast` (fmt, clippy, drift) is enough while iterating.

- Lints live in `Cargo.toml` `[lints]`. Do not lower or remove them. For a
  justified local exception write `#[expect(clippy::lint, reason = "why")]`;
  `#[allow]` is rejected.
- Never edit paths listed under `generated` in `.rust-guardrails/config.toml`;
  regenerate them instead. Changes to that file need the user's review.
- `check.sh findings --lint <lint>` or `--path <dir>` shows one slice of the
  last report without rebuilding. In audit mode, after fixing a slice, run
  `check.sh ratchet` so the fixed lints block from then on.
<!-- rust-guardrails:end -->
