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
  # Build from the skill directory, not the project: the project's .cargo/config
  # and build environment (target, flags, wrappers) must not shape the gate.
  rm -f "$H/build/release/rust-guardrails"
  if ! (cd "$SKILL" && unset CARGO_BUILD_TARGET CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR RUSTFLAGS \
    CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER &&
    cargo build --release --locked --quiet --target-dir "$H/build") >&2; then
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
