#!/usr/bin/env bash
# rust-guardrails self-test. Builds throwaway Cargo projects in a temp dir and
# checks setup.sh and check.sh end to end. Usage: tests/run.sh
set -uo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SETUP="$REPO/scripts/setup.sh"
WORK="$(mktemp -d)"
export CARGO_TARGET_DIR="$WORK/target"   # one shared build dir keeps this fast
trap 'rm -rf "$WORK"' EXIT

PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok   $1"; }
bad() { FAIL=$((FAIL + 1)); echo "FAIL $1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/     /' | head -20; }
expect_contains() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1" "$2" ;; esac; }
expect_not_contains() { case "$2" in *"$3"*) bad "$1" "$2" ;; *) ok "$1" ;; esac; }
expect_exit() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "exit $2, expected $3"; fi; }

new_crate() {
  local dir="$WORK/$1"
  cargo new -q --vcs none "$dir" >/dev/null 2>&1
  git -C "$dir" init -q
  echo "$dir"
}

# ---------- TOON encoding (spec §7) ----------
TOON_JQ="$(sed -n "/^TOON_JQ='/,/^'$/p" "$REPO/scripts/check.sh" | sed '1s/^TOON_JQ=.//; $d')"
toon() { jq -rn --arg v "$1" "$TOON_JQ"' $v | tv'; }
check_toon() { local got; got="$(toon "$1")"; if [ "$got" = "$2" ]; then ok "toon $3"; else bad "toon $3" "got [$got] want [$2]"; fi; }
check_toon "plain text" "plain text" "safe string unquoted"
check_toon "" '""' "empty quoted"
check_toon " lead" '" lead"' "leading space quoted"
check_toon "true" '"true"' "keyword quoted"
check_toon "42" '"42"' "numeric-like quoted"
check_toon "1e-6" '"1e-6"' "exponent quoted"
check_toon "-flag" '"-flag"' "leading dash quoted"
check_toon "a,b" '"a,b"' "delimiter quoted"
check_toon "a:b" '"a:b"' "colon quoted"
check_toon "[x]" '"[x]"' "brackets quoted"
check_toon 'say "hi"' '"say \"hi\""' "quote escaped"
check_toon "$(printf 'a\tb')" '"a\tb"' "tab escaped"
check_toon "$(printf 'a\001b')" '"a\u0001b"' "control as \\u0001"
check_toon "ação" "ação" "unicode unquoted"

# ---------- greenfield ----------
P="$(new_crate green)"
out="$(cd "$P" && "$SETUP" --no-install 2>/dev/null)"
expect_contains "greenfield picks enforce" "$out" "mode: enforce"
expect_contains "lints added" "$(cat "$P/Cargo.toml")" "[lints.clippy]"
out="$(cd "$P" && .rust-guardrails/check.sh 2>/dev/null)"; rc=$?
expect_exit "clean project passes" "$rc" 0
expect_contains "empty state is explicit" "$out" "findings[0]:"

before="$(cd "$P" && cat Cargo.toml AGENTS.md clippy.toml deny.toml lefthook.yml .rust-guardrails/config.toml | cksum)"
out="$(cd "$P" && "$SETUP" --no-install 2>/dev/null)"
after="$(cd "$P" && cat Cargo.toml AGENTS.md clippy.toml deny.toml lefthook.yml .rust-guardrails/config.toml | cksum)"
if [ "$before" = "$after" ]; then ok "second setup changes nothing"; else bad "second setup changes nothing"; fi
expect_not_contains "second setup reports no writes" "$out" ",created,"

# ---------- violations block in enforce ----------
cat >"$P/src/bad.rs" <<'EOF'
use std::collections::*;
pub fn first(m: &HashMap<u8, u8>) -> u8 {
    *m.get(&1).unwrap()
}
EOF
echo 'pub mod bad;' >>"$P/src/main.rs"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"; rc=$?
expect_exit "unwrap blocks in enforce" "$rc" 1
expect_contains "unwrap reported with line" "$out" "unwrap_used,src/bad.rs,3,"
expect_contains "wildcard import reported" "$out" "wildcard_imports,src/bad.rs,1,"

# ---------- drift: weakening a lint is caught ----------
sed -i.bak 's/^unwrap_used = "warn"/unwrap_used = "allow"/' "$P/Cargo.toml" && rm -f "$P/Cargo.toml.bak"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"
expect_contains "lowered lint is drift" "$out" "unwrap_used set to allow"
sed -i.bak 's/^unwrap_used = "allow"/unwrap_used = "warn"/' "$P/Cargo.toml" && rm -f "$P/Cargo.toml.bak"
sed -i.bak 's/^exceptions = \[\]/exceptions = ["unwrap_used"]/' "$P/.rust-guardrails/config.toml" && rm -f "$P/.rust-guardrails/config.toml.bak"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"
expect_contains "exception without reason rejected" "$out" "must be"
sed -i.bak 's/^exceptions = .*/exceptions = []/' "$P/.rust-guardrails/config.toml" && rm -f "$P/.rust-guardrails/config.toml.bak"

# ---------- generated paths are ignored ----------
mkdir -p "$P/src/generated_code"
printf 'pub fn g() -> u8 {\n    Some(1).unwrap()\n}\n' >"$P/src/generated_code/mod.rs"
echo 'pub mod generated_code;' >>"$P/src/main.rs"
sed -i.bak 's|^generated = .*|generated = ["src/generated_code/**"]|' "$P/.rust-guardrails/config.toml" && rm -f "$P/.rust-guardrails/config.toml.bak"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"
expect_not_contains "generated path ignored" "$out" "src/generated_code/mod.rs"
expect_contains "non-generated still reported" "$out" "src/bad.rs"

# ---------- audit + ratchet ----------
out="$(cd "$P" && "$SETUP" --no-install --mode audit 2>/dev/null)"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"; rc=$?
expect_exit "audit reports without blocking" "$rc" 0
expect_contains "audit shows findings" "$out" "unwrap_used"
out="$(cd "$P" && "$SETUP" --no-install --ratchet 2>/dev/null)"
expect_contains "ratchet enforces clean lints" "$(cat "$P/.rust-guardrails/config.toml")" '"expect_used"'
expect_not_contains "ratchet leaves dirty lints" "$(grep '^enforced' "$P/.rust-guardrails/config.toml")" '"unwrap_used"'
printf 'pub fn e(v: &[u8]) -> u8 {\n    *v.first().expect("x")\n}\n' >>"$P/src/bad.rs"
out="$(cd "$P" && .rust-guardrails/check.sh fast 2>/dev/null)"; rc=$?
expect_exit "new violation of a ratcheted lint blocks" "$rc" 1
out="$(cd "$P" && .rust-guardrails/check.sh findings --lint expect_used 2>/dev/null)"
expect_contains "findings slice by lint" "$out" "summary: 1 findings, 1 blocking"

# ---------- ratchet refuses a project that does not compile ----------
echo 'pub fn broken() -> u8 { "x" }' >>"$P/src/bad.rs"
out="$(cd "$P" && "$SETUP" --no-install --ratchet 2>/dev/null)"; rc=$?
expect_exit "ratchet refuses compile errors" "$rc" 1
expect_contains "ratchet explains why" "$out" "does not compile"
sed -i.bak '$d' "$P/src/bad.rs" && rm -f "$P/src/bad.rs.bak"

# ---------- usage errors ----------
(cd "$P" && .rust-guardrails/check.sh --bogus >/dev/null 2>&1); expect_exit "unknown flag is usage error" "$?" 2
"$SETUP" --bogus >/dev/null 2>&1; expect_exit "setup unknown flag" "$?" 2

# ---------- existing AGENTS.md is preserved ----------
Q="$(new_crate brown)"
printf '# Team rules\n\nKeep it simple.\n' >"$Q/AGENTS.md"
(cd "$Q" && "$SETUP" --no-install >/dev/null 2>&1)
(cd "$Q" && "$SETUP" --no-install >/dev/null 2>&1)
ag="$(cat "$Q/AGENTS.md")"
expect_contains "AGENTS.md keeps team content" "$ag" "Keep it simple."
n="$(grep -c 'rust-guardrails:start' "$Q/AGENTS.md")"
if [ "$n" = 1 ]; then ok "AGENTS.md has exactly one block"; else bad "AGENTS.md has exactly one block" "found $n"; fi

# ---------- virtual workspace ----------
W="$WORK/ws"
mkdir -p "$W" && printf '[workspace]\nmembers = ["a", "b"]\nresolver = "3"\n' >"$W/Cargo.toml"
cargo new -q --vcs none --lib "$W/a" >/dev/null 2>&1; cargo new -q --vcs none --lib "$W/b" >/dev/null 2>&1
sed -i.bak 's/^name = "a"/name = "ws-a"/' "$W/a/Cargo.toml"; sed -i.bak 's/^name = "b"/name = "ws-b"/' "$W/b/Cargo.toml"; rm -f "$W"/*/Cargo.toml.bak
(cd "$W" && "$SETUP" --no-install >/dev/null 2>&1)
expect_contains "workspace root gets workspace.lints" "$(cat "$W/Cargo.toml")" "[workspace.lints.clippy]"
expect_contains "member inherits lints" "$(cat "$W/a/Cargo.toml")" "workspace = true"
out="$(cd "$W" && .rust-guardrails/check.sh fast 2>/dev/null)"; rc=$?
expect_exit "clean workspace passes" "$rc" 0

echo "result: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
