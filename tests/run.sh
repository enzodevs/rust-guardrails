#!/usr/bin/env bash
# rust-guardrails self-test. Builds throwaway Cargo projects in a temp dir and
# checks setup.sh and check.sh end to end. Usage: tests/run.sh
# shellcheck disable=SC2016 # yes_if takes code to eval
set -uo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SETUP="$REPO/scripts/setup.sh"
WORK="$(mktemp -d)"
export CARGO_TARGET_DIR="$WORK/target"   # one shared build dir keeps this fast
trap 'rm -rf "$WORK"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t

PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok   $1"; }
bad() { FAIL=$((FAIL + 1)); echo "FAIL $1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/     /' | head -25; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1" "$2" ;; esac; }
hasnt() { case "$2" in *"$3"*) bad "$1" "$2" ;; *) ok "$1" ;; esac; }
code() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "exit $2, expected $3${4:+
$4}"; fi; }
yes_if() { if eval "$2"; then ok "$1"; else bad "$1" "${3:-}"; fi; }
sedi() { sed -i.bak "$1" "$2" && rm -f "$2.bak"; }

new_crate() { # name [lib]
  local dir="$WORK/$1"
  cargo new -q --vcs none ${2:+--lib} --name "rgt-$1" "$dir" >/dev/null 2>&1
  git -C "$dir" init -q
  echo "$dir"
}
setup_in() { (cd "$1" && "$SETUP" --no-install "${@:2}" 2>/dev/null); }
check_in() { (cd "$1" && .rust-guardrails/check.sh "${@:2}" 2>/dev/null); }

# ---------- TOON encoder (spec v4.4 §7) ----------
toon() { jq -L "$REPO/scripts" -rn --arg v "$1" 'include "toon"; $v | tv'; }
t() { local got; got="$(toon "$1")"; if [ "$got" = "$2" ]; then ok "toon $3"; else bad "toon $3" "got [$got] want [$2]"; fi; }
t "plain text" "plain text" "safe string unquoted"
t "" '""' "empty quoted"
t " lead" '" lead"' "leading space quoted"
t "true" '"true"' "keyword quoted"
t "42" '"42"' "numeric-like quoted"
t "1e-6" '"1e-6"' "exponent quoted"
t "-flag" '"-flag"' "leading dash quoted"
t "a,b" '"a,b"' "delimiter quoted"
t "a:b" '"a:b"' "colon quoted"
t "[x]" '"[x]"' "brackets quoted"
t 'say "hi"' '"say \"hi\""' "quote escaped"
t "$(printf 'a\tb')" '"a\tb"' "tab escaped"
t "$(printf 'a\001b')" '"a\u0001b"' "control as \\u0001"
t "ação" "ação" "unicode unquoted"
got="$(jq -L "$REPO/scripts" -rn 'include "toon"; [] | table("findings"; ["a"])')"
yes_if "toon empty array is key: []" '[ "$got" = "findings: []" ]' "$got"

# ---------- builtin ast-grep rules: every HIT line matches, no NO line does ----------
FX="$REPO/tests/fixtures/rules.rs"
for rule in "$REPO"/templates/builtin-rules/*.yml; do
  id="$(awk '/^id:/ { print $2 }' "$rule")"
  want="$(grep -n "HIT $id\$" "$FX" | cut -d: -f1 | paste -sd, -)"
  got="$(ast-grep scan -r "$rule" "$FX" --json=stream 2>/dev/null | jq -r '.range.start.line + 1' | sort -n | paste -sd, -)"
  if [ -n "$want" ] && [ "$want" = "$got" ]; then ok "rule $id matches exactly its fixture lines"; else bad "rule $id matches exactly its fixture lines" "want $want got $got"; fi
done

# ---------- the shipped lint list in check.sh matches the template ----------
tpl="$(awk '/^\[/ {next} /=[ \t]*"allow"/ {next} /^[ \t]*[a-z0-9_]+[ \t]*=/ { n=$0; sub(/[ \t]*=.*/, "", n); gsub(/[ \t]/, "", n); print n }' "$REPO/templates/lints.toml" | sort)"
emb="$(sed -n '/^REQUIRED_LINTS="/,/"$/p' "$REPO/scripts/check.sh" | tr -d '"' | sed 's/^REQUIRED_LINTS=//' | tr ' ' '\n' | grep . | sort)"
yes_if "REQUIRED_LINTS matches templates/lints.toml" '[ "$tpl" = "$emb" ]' "$(diff <(echo "$tpl") <(echo "$emb"))"

# ---------- greenfield ----------
P="$(new_crate green)"
out="$(setup_in "$P")"
has "greenfield picks enforce" "$out" "mode: enforce"
has "lints added" "$(cat "$P/Cargo.toml")" "[lints.clippy]"
has "noisy idiom lint allowed" "$(cat "$P/Cargo.toml")" 'elided_lifetimes_in_paths = "allow"'
out="$(check_in "$P")"; rc=$?
code "clean project passes" "$rc" 0 "$out"
has "empty state is key: []" "$out" "findings: []"
has "report prints exceptions" "$out" "exceptions: 0"

snap() { (cd "$1" && cat Cargo.toml AGENTS.md clippy.toml deny.toml lefthook.yml .rust-guardrails/config.toml | cksum); }
before="$(snap "$P")"; out="$(setup_in "$P")"; after="$(snap "$P")"
if [ "$before" = "$after" ]; then ok "second setup changes nothing"; else bad "second setup changes nothing"; fi
hasnt "second setup reports no writes" "$out" ",created,"
m1="$(ls -l --time-style=+%s.%N "$P/Cargo.toml" 2>/dev/null || stat -f %m "$P/Cargo.toml")"; setup_in "$P" >/dev/null
m2="$(ls -l --time-style=+%s.%N "$P/Cargo.toml" 2>/dev/null || stat -f %m "$P/Cargo.toml")"
yes_if "rerun leaves Cargo.toml untouched" '[ "$m1" = "$m2" ]' "$m1 / $m2"
out="$(cd /tmp && "$P/.rust-guardrails/check.sh" fast 2>/dev/null)"; rc=$?
code "check.sh works from another directory" "$rc" 0 "$out"
(cd "$P" && git add -A && git commit -qm base --no-verify)

# ---------- violations block in enforce; filters never change the verdict ----------
cat >"$P/src/bad.rs" <<'EOF'
use std::collections::*;
pub fn first(m: &HashMap<u8, u8>) -> u8 {
    *m.get(&1).unwrap()
}
EOF
echo 'pub mod bad;' >>"$P/src/main.rs"
out="$(check_in "$P" fast)"; rc=$?
code "unwrap blocks in enforce" "$rc" 1
has "unwrap reported with line" "$out" "unwrap_used,src/bad.rs,3,"
has "wildcard import reported" "$out" "wildcard_imports,src/bad.rs,1,"
out="$(check_in "$P" fast --lint todo)"; rc=$?
code "filtered run keeps exit 1" "$rc" 1
has "filtered run keeps verdict fail" "$out" "check: fail"
has "filtered run says it is filtered" "$out" "filter: lint=todo"
(cd "$P" && git checkout -q -- . && git clean -qfd)

# ---------- drift: ways to switch the gate off ----------
bypass() { # name, then a command that mutates $P; the check must fail with drift
  local name="$1"; shift
  "$@"
  out="$(check_in "$P" fast)"; rc=$?
  if [ "$rc" = 1 ] && case "$out" in *guardrails_drift*) true ;; *) false ;; esac; then ok "drift: $name"; else bad "drift: $name" "$out"; fi
  (cd "$P" && git checkout -q -- . && git clean -qfd)
}
bypass "lint lowered to allow" sedi 's/^unwrap_used = "warn"/unwrap_used = "allow"/' "$P/Cargo.toml"
bypass "lint deleted" sedi '/^unwrap_used = /d' "$P/Cargo.toml"
bypass "group allowed" sh -c "printf '[lints.clippy]\nrestriction = { level = \"allow\", priority = 1 }\n' >/dev/null; sed -i.bak 's/^\[lints.clippy\]/[lints.clippy]\nrestriction = { level = \"allow\", priority = 1 }/' '$P/Cargo.toml'; rm -f '$P/Cargo.toml.bak'"
bypass "warnings allowed" sh -c "sed -i.bak 's/^\[lints.rust\]/[lints.rust]\nwarnings = { level = \"allow\", priority = 1 }/' '$P/Cargo.toml'; rm -f '$P/Cargo.toml.bak'"
bypass "priority allow override" sh -c "sed -i.bak 's/^\[lints.clippy\]/[lints.clippy]\nredundant_closure = { level = \"allow\", priority = 5 }/' '$P/Cargo.toml'; rm -f '$P/Cargo.toml.bak'"
bypass "allow(warnings) in source" sh -c "printf '#![allow(warnings)]\n' | cat - '$P/src/main.rs' >'$P/x' && mv '$P/x' '$P/src/main.rs'"
bypass "allow(allow_attributes) in source" sh -c "printf '#![allow(clippy::allow_attributes, clippy::unwrap_used)]\n' | cat - '$P/src/main.rs' >'$P/x' && mv '$P/x' '$P/src/main.rs'"
bypass "cfg(not(clippy))" sh -c "printf '#[cfg(not(clippy))]\nfn hidden() {}\n' >>'$P/src/main.rs'"
bypass "allow group across lines (rustfmt layout)" sh -c "printf '#![allow(\n    dead_code,\n    clippy::allow_attributes,\n    clippy::unwrap_used\n)]\n' | cat - '$P/src/main.rs' >'$P/x' && mv '$P/x' '$P/src/main.rs'"
bypass "warnings not first in allow list" sh -c "printf '#![allow(dead_code, warnings)]\n' | cat - '$P/src/main.rs' >'$P/x' && mv '$P/x' '$P/src/main.rs'"
bypass "not(clippy) nested in cfg(all)" sh -c "printf '#[cfg(all(not(clippy), unix))]\nfn hidden() {}\n' >>'$P/src/main.rs'"
bypass "allow(warnings) in a non-ASCII file name" sh -c "printf '#![allow(warnings)]\n' >'$P/src/ação.rs' && printf '#[path = \"ação.rs\"]\nmod acao;\n' >>'$P/src/main.rs'"
bypass "rustflags single string" sh -c "mkdir -p '$P/.cargo' && printf '[build]\nrustflags = \"-C debuginfo=0 -Aclippy::unwrap_used\"\n' >'$P/.cargo/config.toml'"
bypass "fake lints table in a multi-line string" sh -c "awk '/^\[lints.clippy\]/ && !d { d=1; print \"[package.metadata.x]\"; print \"s = \\\"\\\"\\\"\"; while ((getline l < \"$P/.rust-guardrails/lints-lints.toml\") > 0) if (l !~ /^#/) print l; print \"\\\"\\\"\\\"\"; print \"\" } { print }' '$P/Cargo.toml' | sed 's/^unwrap_used = \"warn\"/unwrap_used = \"allow\"/; 0,/unwrap_used = \"allow\"/s//unwrap_used = \"warn\"/' >'$P/x' && mv '$P/x' '$P/Cargo.toml'"
bypass "rustflags in .cargo/config.toml" sh -c "mkdir -p '$P/.cargo' && printf '[build]\nrustflags = [\"-Aclippy::unwrap_used\"]\n' >'$P/.cargo/config.toml'"
bypass "generated covers everything" sedi 's|^generated = .*|generated = ["**"]|' "$P/.rust-guardrails/config.toml"
bypass "exception without reason" sedi 's/^exceptions = \[\]/exceptions = ["unwrap_used"]/' "$P/.rust-guardrails/config.toml"
out="$(cd "$P" && RUSTFLAGS="--cap-lints allow" .rust-guardrails/check.sh fast 2>/dev/null)"
has "drift: RUSTFLAGS cap-lints" "$out" "RUSTFLAGS allows or caps lints"
printf '// Note: never use cfg(not(clippy)) or allow(warnings) here.\n' >>"$P/src/main.rs"
out="$(check_in "$P" fast)"; rc=$?
code "comments mentioning attributes do not block" "$rc" 0 "$out"
(cd "$P" && git checkout -q -- .)
printf '#[cfg_attr(clippy, expect(clippy::pedantic, reason = "legacy module"))]\nfn legacy() {}\n' >>"$P/src/main.rs"
sedi 's|^exceptions = \[\]|exceptions = ["source:src/main.rs: legacy module reviewed by the team"]|' "$P/.rust-guardrails/config.toml"
out="$(check_in "$P" fast)"
hasnt "source exception allows a reviewed attribute" "$out" "attribute switches lints off"
(cd "$P" && git checkout -q -- .)
out="$(check_in "$P" fast --require-mode audit)"; rc=$?
code "--require-mode mismatch fails" "$rc" 1
has "--require-mode explains" "$out" "require-mode"
out="$(check_in "$P" fast --require-mode enforce)"; rc=$?
code "--require-mode match passes" "$rc" 0 "$out"
sedi '/^unwrap_used/d' "$P/.rust-guardrails/lints.toml"; sedi '/^unwrap_used = /d' "$P/Cargo.toml"
out="$(check_in "$P" fast)"
has "drift: editing the project lints.toml does not shrink the set" "$out" "unwrap_used missing"
(cd "$P" && git checkout -q -- .)

# ---------- generated paths are ignored ----------
mkdir -p "$P/src/generated_code"
printf '// @generated by a test tool\npub fn g() -> u8 {\n    Some(1).unwrap()\n}\n' >"$P/src/generated_code/mod.rs"
echo 'pub mod generated_code;' >>"$P/src/main.rs"
sedi 's|^generated = .*|generated = ["src/generated_code/**"]|' "$P/.rust-guardrails/config.toml"
out="$(check_in "$P" fast)"
hasnt "generated path ignored" "$out" "src/generated_code/mod.rs"
has "generated globs printed" "$out" "generated[1]:"
(cd "$P" && git checkout -q -- . && git clean -qfd)
mkdir -p "$P/src/handwritten"
printf 'pub fn h() -> u8 {\n    1\n}\n' >"$P/src/handwritten/mod.rs"
echo 'pub mod handwritten;' >>"$P/src/main.rs"
bypass "generated glob over hand-written code" sedi 's|^generated = .*|generated = ["src/handwritten/**"]|' "$P/.rust-guardrails/config.toml"

# ---------- audit + ratchet ----------
printf 'pub fn u() -> u8 {\n    Some(1).unwrap()\n}\n' >"$P/src/bad.rs"; echo 'pub mod bad;' >>"$P/src/main.rs"
setup_in "$P" --mode audit >/dev/null
out="$(check_in "$P" fast)"; rc=$?
code "audit reports without blocking" "$rc" 0 "$out"
has "audit shows findings" "$out" "unwrap_used"
setup_in "$P" --ratchet --mode audit >/dev/null; code "ratchet with --mode is a usage error" "$?" 2
out="$(check_in "$P" ratchet)"; rc=$?
code "ratchet runs" "$rc" 0 "$out"
cfg="$(grep '^enforced' "$P/.rust-guardrails/config.toml")"
has "ratchet enforces clean lints" "$cfg" '"expect_used"'
has "ratchet enforces deny when clean" "$cfg" '"deny"'
hasnt "ratchet leaves dirty lints" "$cfg" '"unwrap_used"'
printf 'pub fn e(v: &[u8]) -> u8 {\n    *v.first().expect("x")\n}\n' >>"$P/src/bad.rs"
out="$(check_in "$P" fast)"; rc=$?
code "new violation of a ratcheted lint blocks" "$rc" 1
out="$(check_in "$P" findings --lint expect_used)"
has "findings slice by lint" "$out" "matching: 1"
echo 'pub fn broken() -> u8 { "x" }' >>"$P/src/bad.rs"
out="$(check_in "$P" ratchet)"; rc=$?
code "ratchet refuses compile errors" "$rc" 1
has "ratchet explains why" "$out" "does not compile"

# ---------- skipped steps are never ratcheted ----------
R="$(new_crate skipped)"
setup_in "$R" --mode audit >/dev/null
NOTOOLS="$WORK/notools"; mkdir -p "$NOTOOLS"
for b in cargo rustc cargo-clippy clippy-driver rustfmt cargo-fmt jq git awk sed grep; do
  p="$(command -v "$b")" && ln -sf "$p" "$NOTOOLS/$b"
done
out="$(cd "$R" && RUST_GUARDRAILS_HOME="/empty" PATH=":/usr/bin:/bin" .rust-guardrails/check.sh ratchet 2>/dev/null)"
has "ratchet with skipped steps stays in audit" "$out" "mode: audit"
has "ratchet names the skipped steps" "$out" "not_measured: deny machete"
hasnt "ratchet does not enforce a skipped deny" "$(grep '^enforced' "$R/.rust-guardrails/config.toml")" '"deny"'

# ---------- mutants: advisory mutation testing of changed lines ----------
M="$(new_crate mutants)"
setup_in "$M" >/dev/null
(cd "$M" && git add -A && git commit -qm base --no-verify)
out="$(check_in "$M" mutants)"
has "mutants with no changes passes" "$out" "no Rust changes vs HEAD"
cat >"$M/src/depth.rs" <<'EOF'
pub fn label(depth: usize) -> &'static str {
    if depth > 3 { "deep" } else { "shallow" }
}

#[cfg(test)]
mod tests {
    #[test]
    fn runs() {
        assert!(!super::label(5).is_empty());
    }
}
EOF
printf 'pub mod depth;\n' | cat - "$M/src/main.rs" >"$M/x" && mv "$M/x" "$M/src/main.rs"
out="$(check_in "$M" mutants)"; rc=$?
code "missed mutants never block" "$rc" 0 "$out"
has "missed mutant reported on the changed line" "$out" "mutant_missed,src/depth.rs,2,"
out="$(check_in "$M" mutants --base no-such-ref)"; rc=$?
code "unknown --base fails" "$rc" 1 "$out"
(cd "$M" && .rust-guardrails/check.sh fast --base HEAD >/dev/null 2>&1); code "--base outside mutants is a usage error" "$?" 2

# ---------- usage errors ----------
(cd "$P" && .rust-guardrails/check.sh --bogus >/dev/null 2>&1); code "check unknown flag" "$?" 2
"$SETUP" --bogus >/dev/null 2>&1; code "setup unknown flag" "$?" 2
hasnt "help does not leak code" "$("$P/.rust-guardrails/check.sh" --help)" "set -uo"

# ---------- mode is measured with the full gate ----------
Q="$(new_crate unuseddep)"
(cd "$Q" && cargo add -q itoa@1 >/dev/null 2>&1)
out="$(setup_in "$Q")"
has "unused dependency means audit" "$out" "mode: audit"

# builtin rules turn on from Cargo.lock
printf 'pub fn n() -> usize {\n    itoa::Buffer::new().format(1).len()\n}\n' >"$Q/src/num.rs"; echo 'mod num;' >>"$Q/src/main.rs"
printf '# requires: itoa >= 1.0\nid: test-on\nlanguage: rust\nseverity: warning\nmessage: on\nrule:\n  pattern: itoa::Buffer::new()\n' >"$Q/.rust-guardrails/builtin-rules/on.yml"
printf '# requires: itoa >= 9.0\nid: test-off\nlanguage: rust\nseverity: warning\nmessage: off\nrule:\n  pattern: itoa::Buffer::new()\n' >"$Q/.rust-guardrails/builtin-rules/off.yml"
out="$(check_in "$Q" all)"
has "builtin rule on when Cargo.lock satisfies requires" "$out" "test-on,src/num.rs,2,"
hasnt "builtin rule off when the version is too low" "$out" "test-off"

# ---------- project-owned files survive ----------
B="$(new_crate brown)"
printf '# Team rules\n\nKeep it simple.\n' >"$B/CLAUDE.md"; ln -s CLAUDE.md "$B/AGENTS.md"
printf '#!/bin/sh\necho my-own-hook\n' >"$B/.git/hooks/pre-commit"; chmod +x "$B/.git/hooks/pre-commit"
printf 'pre-commit:\n  jobs:\n    - name: mine\n      run: echo mine\n' >"$B/.lefthook.yml"
printf '\n[lints.clippy]\nunwrap_used = "deny"\n' >>"$B/Cargo.toml"
out="$(setup_in "$B")"; setup_in "$B" >/dev/null
has "AGENTS.md symlink kept" "$(ls -l "$B/AGENTS.md")" "-> CLAUDE.md"
has "team content kept" "$(cat "$B/CLAUDE.md")" "Keep it simple."
yes_if "exactly one block" '[ "$(grep -c "rust-guardrails:start" "$B/CLAUDE.md")" = 1 ]'
has "hand-written hook untouched" "$(cat "$B/.git/hooks/pre-commit")" "my-own-hook"
has "hook install skipped with reason" "$out" "existing hand-written hooks"
yes_if "no second lefthook config" '[ ! -f "$B/lefthook.yml" ]'
has "partial [lints] merged" "$(cat "$B/Cargo.toml")" 'expect_used = "warn"'
has "existing lint level kept" "$(cat "$B/Cargo.toml")" 'unwrap_used = "deny"'
yes_if "one [lints.clippy] table" '[ "$(grep -c "^\[lints.clippy\]" "$B/Cargo.toml")" = 1 ]' "$(cat "$B/Cargo.toml")"
out="$(check_in "$B" fast)"; rc=$?
code "merged project passes" "$rc" 0 "$out"

D="$(new_crate damaged)"
printf '<!-- rust-guardrails:start -->\nold\n\n## Deploy rules\nNever push on Friday.\n' >"$D/AGENTS.md"
out="$(setup_in "$D")"
has "damaged markers: content kept" "$(cat "$D/AGENTS.md")" "Never push on Friday."
has "damaged markers reported" "$out" "markers are damaged"

# ---------- workspaces, including the dotted lints form ----------
W="$WORK/ws"
mkdir -p "$W" && printf '[workspace]\nmembers = ["a", "b"]\nresolver = "3"\n\n[workspace.lints.rust]\nunsafe_code = "forbid"\n' >"$W/Cargo.toml"
cargo new -q --vcs none --lib --name ws-a "$W/a" >/dev/null 2>&1
cargo new -q --vcs none --lib --name ws-b "$W/b" >/dev/null 2>&1
printf 'lints.workspace = true\n\n[package]\nname = "ws-b"\nversion = "0.1.0"\nedition = "2024"\n' >"$W/b/Cargo.toml"
sedi '/^\[lints\]$/,$d' "$W/a/Cargo.toml"   # cargo new already inherited; let setup add it
setup_in "$W" >/dev/null
has "workspace root gets workspace.lints" "$(cat "$W/Cargo.toml")" "[workspace.lints.clippy]"
has "partial workspace table keeps forbid" "$(cat "$W/Cargo.toml")" 'unsafe_code = "forbid"'
yes_if "one [workspace.lints.rust] table" '[ "$(grep -c "^\[workspace.lints.rust\]" "$W/Cargo.toml")" = 1 ]' "$(cat "$W/Cargo.toml")"
has "member inherits lints" "$(cat "$W/a/Cargo.toml")" "workspace = true"
yes_if "dotted lints form untouched" '[ "$(grep -c lints "$W/b/Cargo.toml")" = 1 ]' "$(cat "$W/b/Cargo.toml")"
yes_if "workspace manifests valid" '(cd "$W" && cargo metadata --no-deps --format-version 1 >/dev/null 2>&1)'
out="$(check_in "$W" fast)"; rc=$?
code "clean workspace passes" "$rc" 0 "$out"

S="$(new_crate selfws)"
printf '\n[workspace]\n\n[workspace.lints.rust]\nunsafe_code = "forbid"\n\n[lints]\nworkspace = true\n' >>"$S/Cargo.toml"
out="$(setup_in "$S")"
has "single-crate workspace merges into workspace.lints" "$(cat "$S/Cargo.toml")" "[workspace.lints.clippy]"
out="$(check_in "$S" fast)"; rc=$?
code "single-crate workspace passes" "$rc" 0 "$out"

N="$WORK/mono"; mkdir -p "$N" && git -C "$N" init -q
cargo new -q --vcs none --name rgt-sub "$N/backend" >/dev/null 2>&1
out="$(setup_in "$N/backend" --ci)"
has "--ci inside a larger repo says why" "$out" ".github/workflows,skipped"

# ---------- ast-grep: broken rules fail loudly, .yaml counts ----------
printf 'id: broken\nlanguage: rust\nrule:\n  bogus_key: foo()\n' >"$W/.rust-guardrails/rules/broken.yaml"
out="$(check_in "$W" all)"; rc=$?
code "broken ast-grep rule blocks" "$rc" 1 "$out"
has "broken rule reported" "$out" "ast-grep failed"
rm -f "$W/.rust-guardrails/rules/broken.yaml"

echo "result: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
