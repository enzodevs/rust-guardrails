#!/bin/sh
# rust-guardrails tools (managed by setup; do not edit). Runs this project's
# rust-guardrails version, which installs the pinned, checksum-verified tools.
# Without that version on this machine (a teammate, CI), it is built once from
# crates.io with `cargo install --locked` (checksums verified against the index).
V=__VERSION__
H="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
D="$H/bin/.store/rust-guardrails-$V"
if [ ! -x "$D/rust-guardrails" ]; then
  case "${1:-}" in
    -h | --help)
      echo "Usage: install-tools.sh [--check]"
      echo "  --check   report what is installed or missing; install nothing"
      exit 0 ;;
    --check)
      echo "error: rust-guardrails $V is not installed on this machine"
      echo "help: run .rust-guardrails/install-tools.sh to install it"
      exit 1 ;;
  esac
  command -v cargo >/dev/null 2>&1 || { echo "error: cargo not found"; echo "help: install Rust from https://rustup.rs"; exit 1; }
  echo "rust-guardrails: installing rust-guardrails $V from crates.io (once per version)" >&2
  T="$H/.install-$$"
  rm -rf "$T"
  if ! cargo install --locked --quiet --root "$T" --version "=$V" rust-guardrails >&2; then
    rm -rf "$T"
    echo "error: could not install rust-guardrails $V from crates.io"
    echo "help: see the cargo output above, or run scripts/setup.sh from the rust-guardrails skill"
    exit 1
  fi
  mkdir -p "$D" && mv -f "$T/bin/rust-guardrails" "$D/rust-guardrails"; rc=$?
  rm -rf "$T"
  [ "$rc" = 0 ] || { echo "error: could not install rust-guardrails into $D"; exit 1; }
fi
exec "$D/rust-guardrails" install-tools "$@"
