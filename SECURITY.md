# Security

rust-guardrails downloads and runs pinned tools, so a weakness in checksum
verification, the install path or the bootstrap is a security issue. So is a way
to make the gate pass while it should block, if it can be used against a project
that relies on it.

Please report these privately through
[GitHub private vulnerability reporting](https://github.com/enzodevs/rust-guardrails/security/advisories/new),
not in a public issue. Expect a first reply within a week.
