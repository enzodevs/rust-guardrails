#!/usr/bin/env bash
# rust-guardrails: install the pinned tooling from official releases.
# Every download is verified against a pinned SHA-256 before it is unpacked.
# Linux and macOS, bash 3.2+, no sudo. Idempotent: installed versions are skipped.
#
# Usage: install-tools.sh [--check] [--help]
#   --check   report what is installed or missing; install nothing
set -euo pipefail

GUARDRAILS_HOME="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
BIN_DIR="$GUARDRAILS_HOME/bin"

usage() {
  sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'
}

CHECK_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --check) CHECK_ONLY=1 ;;
    -h | --help) usage; exit 0 ;;
    *)
      echo "error: unknown flag $arg"
      echo "help: install-tools.sh [--check]"
      exit 2
      ;;
  esac
done

# Pinned releases. Versions are at least 7 days old when pinned (supply-chain buffer).
# Format: tool version platform kind sha256 url
# platform: linux-x86_64 linux-aarch64 macos-x86_64 macos-aarch64
# kind: bin (raw binary), tgz, zip. Prefer static musl builds; ast-grep musl is dynamic, so it uses gnu. A missing platform falls back to `cargo install --locked`.
MANIFEST='
jq 1.8.2 linux-x86_64 bin b1c22172dd303f3be49e935aa56aa48a8b7a46e0bc838b4997d3bb451495870f https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-amd64
jq 1.8.2 linux-aarch64 bin 8b85c817833814ddca00a144c33705546355afccf0cf39b188f3cdb48b852309 https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-arm64
jq 1.8.2 macos-x86_64 bin e94b266e3c26690550006abe63152b782280f4e14374accdf04cbde844f00bc0 https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-macos-amd64
jq 1.8.2 macos-aarch64 bin 2d75340ba57a4b4b4c8708a21c2dc8e958a48aaa8bba13b27f77f6e4c0eca07e https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-macos-arm64
lefthook 2.2.2 linux-x86_64 bin 4fbf89eb7748c6aed84d833ee1a29edac48fae614468ca9a82896ec32f2800b6 https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_Linux_x86_64
lefthook 2.2.2 linux-aarch64 bin a4d4bf78d902af1a148bf0662af08e13b791061e46e6e2183b0660eed96b43f6 https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_Linux_arm64
lefthook 2.2.2 macos-x86_64 bin b02f6ee5e87b54de138ea532dfdb42c4b88400b5f8cfab0900e5155fc81c1713 https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_MacOS_x86_64
lefthook 2.2.2 macos-aarch64 bin 049c648578c056a180519c4d8c31d5436dbb9df74369b2e29611aae99d7e9b36 https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_MacOS_arm64
cargo-deny 0.22.0 linux-x86_64 tgz 98c56e6a408bfa5c3c60744b6015aaa6aa08f743fdeb88386d06fca035bb1786 https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-x86_64-unknown-linux-musl.tar.gz
cargo-deny 0.22.0 linux-aarch64 tgz 4818d44cdcac285776336504fca722493ab634d3377b94a462e98aad3f41484a https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-aarch64-unknown-linux-musl.tar.gz
cargo-deny 0.22.0 macos-aarch64 tgz aa23e2f32eaf0b92efb36de3fc925f3e1b841fdafcc555ddab43d4d146cec251 https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-aarch64-apple-darwin.tar.gz
cargo-machete 0.10.1 linux-x86_64 tgz 785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5 https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-unknown-linux-musl.tar.gz
cargo-machete 0.10.1 linux-aarch64 tgz 32271da65eee1b52af60aad7ed34c0466d05b58988fbaeadda510bcef5765282 https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-aarch64-unknown-linux-musl.tar.gz
cargo-machete 0.10.1 macos-x86_64 tgz 19c7384d636a27032ff0b4695b67e79b75a366e5c0573b220bd12bc71b59b435 https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-apple-darwin.tar.gz
cargo-machete 0.10.1 macos-aarch64 tgz 0659860970e26179d730d1a2e99fc6513e41fea122ad5451d7ae43234fc1ebab https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-aarch64-apple-darwin.tar.gz
cargo-nextest 0.9.152 linux-x86_64 tgz 521c5f790ed07ee69d0a88403d9d86a8c8ab27977f12fc73f22aa4e7e14a0f71 https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-x86_64-unknown-linux-musl.tar.gz
cargo-nextest 0.9.152 linux-aarch64 tgz f168dbfe9c9c3a4b247cf10d9c260f3dac90a1373f5c4b1bfd3b0b8ac8d77095 https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-aarch64-unknown-linux-musl.tar.gz
cargo-nextest 0.9.152 macos-x86_64 tgz 2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76 https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-universal-apple-darwin.tar.gz
cargo-nextest 0.9.152 macos-aarch64 tgz 2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76 https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-universal-apple-darwin.tar.gz
ast-grep 0.51.3 linux-x86_64 zip 22803eb0c5bf83164fb7fd76d4721d355ecf0c8466ef47342c1ec7d80897ca47 https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-x86_64-unknown-linux-gnu.zip
ast-grep 0.51.3 linux-aarch64 zip 5b44fd68e78744934b359b07badce347d4197ed50b341d50f1f99d056ecedb08 https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-aarch64-unknown-linux-gnu.zip
ast-grep 0.51.3 macos-x86_64 zip af04ed50179e51316a0139b8bb39502a3841d6c8e9fd9a4bac40987a8c7c3acd https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-x86_64-apple-darwin.zip
ast-grep 0.51.3 macos-aarch64 zip 7954eab1e2803d1485f263377be7f359db6d3915312b5d773cd575eb009330b1 https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-aarch64-apple-darwin.zip
cargo-mutants 27.1.0 linux-x86_64 tgz dfe6dc37d0342c891d2829b5a695aa57c2d0edecef7e7d0399a30cc6e206411e https://github.com/sourcefrog/cargo-mutants/releases/download/v27.1.0/cargo-mutants-x86_64-unknown-linux-gnu.tar.gz
cargo-mutants 27.1.0 macos-x86_64 tgz 7109a9e9673fe0b977f622e6f32383b6d1cbbf3fbb63b7c30db3267462c74670 https://github.com/sourcefrog/cargo-mutants/releases/download/v27.1.0/cargo-mutants-x86_64-apple-darwin.tar.gz
'
TOOLS='jq lefthook cargo-deny cargo-machete cargo-nextest ast-grep cargo-mutants'
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

tilde() {
  case "$1" in
    "$HOME"/*) printf '~%s\n' "${1#"$HOME"}" ;;
    *) printf '%s\n' "$1" ;;
  esac
}

detect_platform() {
  local os arch
  case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    *) echo "error: unsupported OS $(uname -s) (Linux and macOS only)"; exit 1 ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) echo "error: unsupported CPU $(uname -m)"; exit 1 ;;
  esac
  echo "$os-$arch"
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

# Prints "version kind sha url" for tool+platform, or nothing.
lookup() {
  printf '%s\n' "$MANIFEST" | awk -v t="$1" -v p="$2" '$1 == t && $3 == p { print $2, $4, $5, $6; exit }'
}

pinned_version() {
  printf '%s\n' "$MANIFEST" | awk -v t="$1" '$1 == t { print $2; exit }'
}

# Smoke test: the binary runs on this machine. cargo-mutants only answers as a cargo subcommand.
runs() { case "$(basename "$1")" in cargo-mutants) "$1" mutants --version ;; *) "$1" --version ;; esac >/dev/null 2>&1; }

install_from_release() {
  local tool="$1" version="$2" kind="$3" sha="$4" url="$5"
  local dest="$BIN_DIR/.store/$tool-$version" tmp="$WORK/$tool" actual file
  mkdir -p "$tmp"
  echo "installing $tool $version" >&2
  # Runs inside `if`, where set -e is off: every step checks its own status.
  if ! curl -fsSL --retry 2 -o "$tmp/download" "$url"; then
    echo "error: download failed for $tool $version ($url)"
    echo "help: check the network and rerun; nothing was installed"
    return 1
  fi
  actual="$(sha256_of "$tmp/download")"
  if [ "$actual" != "$sha" ]; then
    echo "error: checksum mismatch for $tool $version"
    echo "  expected $sha"
    echo "  got      $actual"
    echo "help: nothing was installed; the download may be tampered with or the pin is wrong"
    return 1
  fi
  mkdir -p "$tmp/out" || return 1
  case "$kind" in
    bin) cp "$tmp/download" "$tmp/out/$tool" ;;
    tgz) tar -xzf "$tmp/download" -C "$tmp/out" ;;
    zip) unzip -q "$tmp/download" -d "$tmp/out" ;;
  esac || { echo "error: could not unpack the $tool $version download"; return 1; }
  file="$(find "$tmp/out" -type f -name "$tool" | head -n 1)"
  if [ -z "$file" ]; then
    echo "error: $tool binary not found inside the $tool $version archive"
    return 1
  fi
  chmod +x "$file"
  if ! runs "$file"; then
    echo "error: $tool $version does not run on this machine"
    return 1
  fi
  # Copy under a temp name, then rename: an interrupted install never leaves a stub.
  if ! { mkdir -p "$dest" && cp "$file" "$dest/.$tool.partial" && mv -f "$dest/.$tool.partial" "$dest/$tool" &&
    ln -sf "$dest/$tool" "$BIN_DIR/$tool"; }; then
    echo "error: could not install $tool into $(tilde "$dest")"
    return 1
  fi
}

install_with_cargo() {
  local tool="$1" version="$2"
  local dest="$BIN_DIR/.store/$tool-$version"
  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: no prebuilt $tool for this platform and cargo is not installed"
    return 1
  fi
  # No pinned binary hash here: cargo verifies crate checksums against the crates.io index.
  echo "installing $tool $version with cargo install --locked (no prebuilt binary for this platform)" >&2
  cargo install --locked --quiet --root "$WORK/cargo-$tool" "$tool@$version" || return 1
  if ! { mkdir -p "$dest" && cp "$WORK/cargo-$tool/bin/$tool" "$dest/.$tool.partial" && mv -f "$dest/.$tool.partial" "$dest/$tool" &&
    ln -sf "$dest/$tool" "$BIN_DIR/$tool"; }; then
    echo "error: could not install $tool into $(tilde "$dest")"
    return 1
  fi
}

ensure_rustup_components() {
  if ! command -v rustup >/dev/null 2>&1; then
    command -v cargo >/dev/null 2>&1 || {
      echo "error: Rust is not installed"
      echo "help: install it from https://rustup.rs, then rerun this script"
      exit 1
    }
    return 0
  fi
  local missing=""
  cargo clippy --version >/dev/null 2>&1 || missing="$missing clippy"
  cargo fmt --version >/dev/null 2>&1 || missing="$missing rustfmt"
  if [ -n "$missing" ]; then
    if [ "$CHECK_ONLY" = 1 ]; then
      echo "rustup components missing:$missing"
    else
      echo "installing rustup components:$missing" >&2
      # shellcheck disable=SC2086
      rustup component add $missing >&2
    fi
  fi
}

main() {
  local platform tool row version rows="" status installed=0 skipped=0 missing=0 failed=0
  platform="$(detect_platform)"
  mkdir -p "$BIN_DIR"
  ensure_rustup_components

  for tool in $TOOLS; do
    version="$(pinned_version "$tool")"
    if [ -x "$BIN_DIR/.store/$tool-$version/$tool" ] && runs "$BIN_DIR/.store/$tool-$version/$tool"; then
      status=installed; skipped=$((skipped + 1))
    elif [ "$CHECK_ONLY" = 1 ]; then
      status=missing; missing=$((missing + 1))
    else
      row="$(lookup "$tool" "$platform")"
      if [ -n "$row" ]; then
        # shellcheck disable=SC2086
        set -- $row
        if install_from_release "$tool" "$1" "$2" "$3" "$4" >&2; then status=new; else status=failed; fi
      elif install_with_cargo "$tool" "$version" >&2; then status=new-from-source
      else status=failed; fi
      case "$status" in new*) installed=$((installed + 1)) ;; *) failed=$((failed + 1)) ;; esac
    fi
    rows="$rows  $tool,$version,$status
"
  done
  # shellcheck disable=SC2086 # count words on purpose
  echo "tools[$(printf '%s\n' $TOOLS | grep -c .)]{tool,version,status}:"
  printf '%s' "$rows"
  echo "bin: $(tilde "$BIN_DIR")"
  echo "new: $installed"
  echo "already_installed: $skipped"
  echo "missing: $missing"
  echo "failed: $failed"
  if [ "$missing" -gt 0 ]; then
    echo "help[1]{hint}:"
    echo '  "Run install-tools.sh without --check to install the missing tools"'
  fi
  [ "$failed" = 0 ]
}

main
