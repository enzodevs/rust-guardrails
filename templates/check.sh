#!/bin/sh
# rust-guardrails gate (managed by setup; do not edit). Help: check.sh --help
V=__VERSION__
B="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}/bin/.store/rust-guardrails-$V/rust-guardrails"
if [ ! -x "$B" ]; then
  echo "error: rust-guardrails $V is not installed"
  echo "help: run .rust-guardrails/install-tools.sh"
  exit 1
fi
RUST_GUARDRAILS_ROOT="$(cd "$(dirname "$0")/.." && pwd)" exec "$B" check "$@"
