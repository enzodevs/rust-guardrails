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

Docs: https://ast-grep.github.io/guide/rule-config.html
