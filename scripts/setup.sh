#!/bin/sh
# rust-guardrails setup: build the rust-guardrails binary from this skill once
# (cached per version and source), then run `rust-guardrails setup` in the
# current directory. Flags: see `setup.sh --help`.
set -u
SKILL="$(cd "$(dirname "$0")/.." && pwd)"
V="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$SKILL/Cargo.toml" | head -n 1)"
H="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
D="$H/bin/.store/rust-guardrails-$V"
command -v cargo >/dev/null 2>&1 || { echo "error: cargo not found"; echo "help: install Rust from https://rustup.rs"; exit 1; }
# shellcheck disable=SC2046 # file list: no spaces in the skill's own paths
SUM="$(cd "$SKILL" && cat Cargo.toml Cargo.lock $(find src templates -type f | LC_ALL=C sort) | cksum)"
if [ ! -x "$D/rust-guardrails" ] || [ "$(cat "$D/source.cksum" 2>/dev/null)" != "$SUM" ]; then
  echo "rust-guardrails: building rust-guardrails $V (once per version)" >&2
  if ! cargo build --release --locked --quiet --manifest-path "$SKILL/Cargo.toml" --target-dir "$H/build" >&2; then
    echo "error: could not build rust-guardrails $V"
    echo "help: see the cargo output above"
    exit 1
  fi
  if ! { mkdir -p "$D" && cp "$H/build/release/rust-guardrails" "$D/.rust-guardrails.partial" &&
    mv -f "$D/.rust-guardrails.partial" "$D/rust-guardrails" && printf '%s\n' "$SUM" >"$D/source.cksum"; }; then
    echo "error: could not install rust-guardrails into $D"
    exit 1
  fi
fi
exec "$D/rust-guardrails" setup "$@"
