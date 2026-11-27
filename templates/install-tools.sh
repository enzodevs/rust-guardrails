#!/bin/sh
# rust-guardrails tools (managed by setup; do not edit). Installs this project's
# rust-guardrails version, then the pinned, checksum-verified tools it runs.
V=__VERSION__
D="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}/bin/.store/rust-guardrails-$V"
if [ ! -x "$D/rust-guardrails" ]; then
  command -v cargo >/dev/null 2>&1 || { echo "error: cargo not found"; echo "help: install Rust from https://rustup.rs"; exit 1; }
  echo "installing rust-guardrails $V with cargo install --locked" >&2
  T="$(mktemp -d)" || exit 1
  if cargo install --locked --quiet --root "$T" "rust-guardrails@$V" >&2 && mkdir -p "$D" &&
    cp "$T/bin/rust-guardrails" "$D/.rust-guardrails.partial" && mv -f "$D/.rust-guardrails.partial" "$D/rust-guardrails"; then
    rm -rf "$T"
  else
    rm -rf "$T"
    echo "error: could not install rust-guardrails $V"
    echo "help: rerun setup.sh from the rust-guardrails skill"
    exit 1
  fi
fi
exec "$D/rust-guardrails" install-tools "$@"
