#!/bin/sh
# rust-guardrails tools (managed by setup; do not edit). Runs this project's
# rust-guardrails version, which installs the pinned, checksum-verified tools.
V=__VERSION__
B="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}/bin/.store/rust-guardrails-$V/rust-guardrails"
if [ -x "$B" ]; then
  exec "$B" install-tools "$@"
fi
# rust-guardrails is not published yet, so nothing is downloaded for it here.
case "${1:-}" in
  -h | --help) echo "Usage: install-tools.sh [--check]"; echo "  --check   report what is installed or missing; install nothing" ;;
  *) echo "error: rust-guardrails $V is not installed on this machine"
     echo "help: run scripts/setup.sh from the rust-guardrails skill in this project; it builds $V once" ;;
esac
[ "${1:-}" = -h ] || [ "${1:-}" = --help ]
