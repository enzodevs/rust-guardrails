# Project rules (ast-grep)

Put one rule per `.yml` file here for architecture rules that clippy cannot
express. `check.sh all` runs them and reports each match as a finding.

```yaml
# rules/no-sqlx-outside-db.yml
id: no-sqlx-outside-db
language: rust
severity: error
message: SQL lives in src/db/; call a function from there instead
rule:
  pattern: sqlx::query($$$ARGS)
ignores:
  - src/db/**
```

Builtin rules live in `../builtin-rules/` (managed by setup; do not edit). Each
starts with `# requires: <crate> [>= x.y]` and runs only while Cargo.lock
satisfies it. They target code that compiles but is wrong for the resolved
version, usually API knowledge from an older release.

Docs: https://ast-grep.github.io/guide/rule-config.html
