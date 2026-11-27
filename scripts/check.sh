#!/usr/bin/env bash
# rust-guardrails check: the single quality gate for this Rust project.
# Output is TOON on stdout; progress goes to stderr; logs in <target>/rust-guardrails/.
#
# Usage: check.sh [all|fast|findings|ratchet|mutants] [flags]
#   all (default)  fmt, clippy, drift, tests, cargo-deny, cargo-machete, ast-grep
#   fast           fmt, clippy, drift (pre-commit)
#   findings       show the last report again, without rebuilding
#   ratchet        audit mode: run all, then enforce every check that reached zero
#   mutants        mutation-test the Rust lines changed vs --base (default HEAD,
#                  plus untracked files); advisory, never blocks; minutes, not seconds
# Flags (all, fast, findings):
#   --lint NAME    show only this lint/rule     --path PREFIX  only files under PREFIX
#   --limit N      rows to show (default 20, 0 = all)
#   --require-mode MODE  fail unless config.toml mode is MODE (use enforce in CI)
#   --base REF     mutants only: compare against REF (for a branch: --base main)
#   -h, --help     this help                    -V, --version  print version
# Exit: 0 = no blocking findings, 1 = blocking findings or setup error, 2 = usage error.
# Filters change what is shown, never the verdict or the exit code.

# shellcheck disable=SC2016 # jq programs: $vars and backticks are jq/markdown, not shell
set -uo pipefail

VERSION="0.2.0"
SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF_DIR/.." && pwd)"
CFG="$SELF_DIR/config.toml"
GUARDRAILS_HOME="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
PATH="$GUARDRAILS_HOME/bin:$PATH"
export PATH

# The shipped lint set. Kept here, not read from a project file, so editing a
# project file cannot shrink it. tests/run.sh checks it matches templates/lints.toml.
REQUIRED_LINTS="rust_2018_idioms unsafe_code let_underscore_drop unwrap_used expect_used panic todo
unreachable unimplemented dbg_macro exit allow_attributes allow_attributes_without_reason redundant_clone
implicit_clone clone_on_ref_ptr needless_pass_by_value inefficient_to_string rc_mutex wildcard_imports
enum_glob_use fn_params_excessive_bools struct_excessive_bools map_err_ignore let_underscore_must_use
match_wild_err_arm await_holding_lock await_holding_refcell_ref unused_async large_futures
cast_possible_truncation cast_sign_loss cast_possible_wrap cast_lossless undocumented_unsafe_blocks
multiple_unsafe_ops_per_block mem_forget string_add match_wildcard_for_single_variants unused_self
needless_continue"
# Lint groups that, set to allow, silence the shipped lints.
LINT_GROUPS="warnings all restriction pedantic nursery style complexity correctness suspicious perf cargo"

usage() { sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; }

CMD=all LINT_FILTER="" PATH_FILTER="" LIMIT=20 REQUIRE_MODE="" BASE=""
while [ $# -gt 0 ]; do
  case "$1" in
    all | fast | findings | ratchet | mutants) CMD="$1" ;;
    --base) [ $# -ge 2 ] || { echo "error: --base needs a git ref"; exit 2; }; BASE="$2"; shift ;;
    --lint) [ $# -ge 2 ] || { echo "error: --lint needs a value"; exit 2; }; LINT_FILTER="${2#clippy::}"; shift ;;
    --path) [ $# -ge 2 ] || { echo "error: --path needs a value"; exit 2; }; PATH_FILTER="${2#./}"; shift ;;
    --limit)
      [ $# -ge 2 ] || { echo "error: --limit needs a value"; exit 2; }
      case "$2" in '' | *[!0-9]*) echo "error: --limit must be a number"; exit 2 ;; esac
      LIMIT="$2"; shift ;;
    --require-mode)
      [ $# -ge 2 ] || { echo "error: --require-mode needs audit or enforce"; exit 2; }
      case "$2" in audit | enforce) REQUIRE_MODE="$2" ;; *) echo "error: --require-mode must be audit or enforce"; exit 2 ;; esac
      shift ;;
    -h | --help) usage; exit 0 ;;
    -V | -v | --version) echo "$VERSION"; exit 0 ;;
    *)
      echo "error: unknown argument $1"
      echo "help: check.sh [all|fast|findings|ratchet|mutants] [--lint NAME] [--path PREFIX] [--limit N] [--require-mode MODE] [--base REF]"
      exit 2 ;;
  esac
  shift
done
if [ "$CMD" = ratchet ] && { [ -n "$LINT_FILTER" ] || [ -n "$PATH_FILTER" ]; }; then
  echo "error: ratchet takes no filters"; exit 2
fi
if [ -n "$BASE" ] && [ "$CMD" != mutants ]; then
  echo "error: --base only applies to mutants"; exit 2
fi

fail_setup() {
  if command -v jq >/dev/null 2>&1 && [ -f "$SELF_DIR/toon.jq" ]; then
    jq -L "$SELF_DIR" -rn --arg e "$1" --arg h "${2:-}" 'include "toon"; kv("error"; $e), (if $h != "" then kv("help"; $h) else empty end)'
  else
    echo "error: $1"
    [ -n "${2:-}" ] && echo "help: $2"
  fi
  exit 1
}

command -v cargo >/dev/null 2>&1 || fail_setup "cargo not found" "install Rust from https://rustup.rs"
command -v jq >/dev/null 2>&1 || fail_setup "jq not found" "run .rust-guardrails/install-tools.sh"
[ -f "$SELF_DIR/toon.jq" ] || fail_setup "missing .rust-guardrails/toon.jq" "rerun the rust-guardrails setup.sh"
[ -f "$ROOT/Cargo.toml" ] || fail_setup "no Cargo.toml at $ROOT" "check.sh must live in <project>/.rust-guardrails/"
[ -f "$CFG" ] || fail_setup "missing .rust-guardrails/config.toml" "run the rust-guardrails setup.sh in this project"
META="$(cd "$ROOT" && cargo metadata --no-deps --format-version 1 2>/dev/null)" ||
  fail_setup "cargo metadata failed" "run cargo metadata in the project root to see why"
OUT_DIR="$(printf '%s' "$META" | jq -r .target_directory)/rust-guardrails"
MEMBER_NAMES="$(printf '%s' "$META" | jq -c '[.packages[].name]')"
TJQ() { jq -L "$SELF_DIR" "$@"; }
tilde() { case "$1" in "$HOME"/*) printf '~%s' "${1#"$HOME"}" ;; *) printf '%s' "$1" ;; esac; }
relroot() { case "$1" in "$ROOT"/*) printf '%s' "${1#"$ROOT"/}" ;; *) tilde "$1" ;; esac; }

# ---------- config (.rust-guardrails/config.toml, a deliberately tiny TOML subset) ----------
cfg_str() {
  awk -v k="$1" '
    { line = $0; sub(/[ \t]+#.*$/, "", line) }
    line ~ "^[ \t]*" k "[ \t]*=" { sub(/^[^=]*=[ \t]*/, "", line); gsub(/"/, "", line); gsub(/[ \t]+$/, "", line); print line; exit }
  ' "$CFG"
}
cfg_list() {
  awk -v k="$1" '
    { line = $0; if (line ~ /^[ \t]*#/) next }
    !inside && line ~ "^[ \t]*" k "[ \t]*=" { inside = 1; sub(/^[^=]*=/, "", line) }
    inside {
      s = line
      while (match(s, /"[^"]*"/)) { print substr(s, RSTART + 1, RLENGTH - 2); s = substr(s, RSTART + RLENGTH) }
      if (line ~ /\]/) inside = 0
    }
  ' "$CFG"
}
# Rewrite one top-level key in place; `cat >` keeps the file's mode and symlinks.
cfg_set() {
  local tmp; tmp="$(mktemp)"
  awk -v k="$1" -v v="$2" '
    skip && /\]/ { skip = 0; next }
    skip { next }
    $0 ~ "^" k "[ \t]*=" { print k " = " v; if ($0 ~ /\[/ && $0 !~ /\]/) skip = 1; next }
    { print }' "$CFG" >"$tmp" && cat "$tmp" >"$CFG"
  rm -f "$tmp"
}

MODE="$(cfg_str mode)"
case "$MODE" in audit | enforce) ;; *) fail_setup "mode must be audit or enforce in .rust-guardrails/config.toml (got $MODE)" ;; esac
[ -z "$REQUIRE_MODE" ] || [ "$MODE" = "$REQUIRE_MODE" ] ||
  fail_setup "mode is $MODE but --require-mode $REQUIRE_MODE was given" "the mode in .rust-guardrails/config.toml was changed; restore it or update the CI call"
TEST_RUNNER="$(cfg_str test_runner)"
GENERATED_JSON="$(cfg_list generated | jq -R . | jq -sc 'map(select(. != ""))')"
ENFORCED_JSON="$(cfg_list enforced | jq -R . | jq -sc 'map(select(. != ""))')"
EXCEPTIONS="$(cfg_list exceptions)"
EXCEPTION_COUNT="$(printf '%s\n' "$EXCEPTIONS" | grep -c .)"

# glob (src/**/gen/*.rs) -> anchored ERE
glob_to_regex() {
  printf '%s' "$1" | sed -e 's/[.+()^$|{}]/\\&/g' -e 's/\*\*\//<DS>/g' -e 's/\*\*/<D>/g' -e 's/\*/[^\/]*/g' \
    -e 's/?/[^\/]/g' -e 's/<DS>/(.*\/)?/g' -e 's/<D>/.*/g'
}
GENERATED_RE=""
while IFS= read -r g; do
  [ -n "$g" ] || continue
  GENERATED_RE="${GENERATED_RE:+$GENERATED_RE|}^$(glob_to_regex "$g")$"
done <<EOF
$(cfg_list generated)
EOF
is_generated() { [ -n "$GENERATED_RE" ] && printf '%s\n' "$1" | grep -Eq "$GENERATED_RE"; }

# ---------- run state: a private dir per run, published atomically at the end ----------
mkdir -p "$OUT_DIR/logs"
RUN="$(mktemp -d "$OUT_DIR/.run.XXXXXX")" || fail_setup "cannot create a run directory in $(tilde "$OUT_DIR")"
trap 'rm -rf "$RUN"' EXIT
FINDINGS="$RUN/findings.jsonl"
STEPS="$RUN/steps.jsonl"
: >"$FINDINGS"; : >"$STEPS"
LOGS="$RUN/logs"
mkdir -p "$LOGS"
progress() { echo "rust-guardrails: $*" >&2; }

# add_finding step lint file line message [kind]
#   kind: normal (blocks in enforce or when ratcheted), hard (always blocks), advisory (never blocks)
add_finding() {
  jq -cn --arg step "$1" --arg lint "$2" --arg file "$3" --argjson line "${4:-0}" --arg message "$5" --arg kind "${6:-normal}" \
    '{step: $step, lint: $lint, file: $file, line: $line, message: ($message | .[0:200]), kind: $kind}' >>"$FINDINGS"
}
add_step() { jq -cn --arg step "$1" --arg status "$2" --arg note "${3:-}" '{step: $step, status: $status, note: $note}' >>"$STEPS"; }
step_has_findings() { jq -e --arg s "$1" 'select(.step == $s)' "$FINDINGS" >/dev/null 2>&1; }
tail_note() { tail -n "${2:-4}" "$1" | tr '\n' ' ' | cut -c1-240; }

# ---------- steps ----------
step_fmt() {
  progress "fmt"
  local log="$LOGS/fmt.log" f n=0
  if (cd "$ROOT" && cargo fmt --all -- --check -l) >"$log" 2>&1; then add_step fmt pass; return; fi
  while IFS= read -r f; do
    f="$(relroot "$f")"
    [ -f "$ROOT/$f" ] || continue
    n=$((n + 1))
    is_generated "$f" && continue
    add_finding fmt rustfmt "$f" 0 "not formatted; run cargo fmt --all"
  done <"$log"
  [ "$n" = 0 ] && add_finding fmt rustfmt Cargo.toml 0 "cargo fmt failed: $(tail_note "$log")" hard
  if step_has_findings fmt; then add_step fmt fail; else add_step fmt pass "only generated files unformatted"; fi
}

step_clippy() {
  progress "clippy (cargo clippy --workspace --all-targets)"
  local json="$LOGS/clippy.jsonl" log="$LOGS/clippy.log" rc
  (cd "$ROOT" && cargo clippy --workspace --all-targets --message-format=json >"$json" 2>"$log")
  rc=$?
  if ! jq -c --arg gen "$GENERATED_RE" '
    select(.reason == "compiler-message") | .message
    | select(.level == "warning" or .level == "error")
    | (.spans | map(select(.is_primary)) | first) as $s
    | select($s != null)
    | ((.code.code // "") | sub("^clippy::"; "")) as $code
    | {step: "clippy", lint: (if $code == "" then "compile_error" else $code end),
       file: $s.file_name, line: $s.line_start,
       message: (.message | split("\n")[0] | .[0:200]),
       kind: (if .level == "error" then "hard" else "normal" end)}
    | select(($gen == "") or ((.file | test($gen)) | not))
  ' "$json" >"$RUN/clippy.jsonl"; then
    add_finding clippy guardrails_internal "" 0 "could not parse clippy output; see $(tilde "$json")" hard
  fi
  jq -sc 'unique_by([.lint, .file, .line, .message]) | .[]' "$RUN/clippy.jsonl" >>"$FINDINGS"
  if [ "$rc" != 0 ] && ! grep -q '"level":"error"' "$json"; then
    add_finding clippy cargo Cargo.toml 0 "cargo clippy failed: $(tail_note "$log")" hard
  fi
  if [ "$rc" != 0 ] || step_has_findings clippy; then add_step clippy fail; else add_step clippy pass; fi
}

# Detects the ways an agent can switch the gate off without touching code under test.
step_drift() {
  progress "drift"
  local ex r manifest holder prefix holders="" lints lint level name src f files cfgf dir
  drift() { add_finding drift guardrails_drift "$1" "${3:-0}" "$2" hard; }

  # Exceptions must carry a reason.
  SOURCE_EXCEPTIONS=""
  while IFS= read -r ex; do
    [ -n "$ex" ] || continue
    case "$ex" in
      source:*:*)
        r="${ex#source:}"; f="${r%%:*}"; r="${r#*:}"; r="${r# }"
        if [ -n "$f" ] && [ -n "$r" ]; then SOURCE_EXCEPTIONS="$SOURCE_EXCEPTIONS
$f"; else drift .rust-guardrails/config.toml "exception $ex must be source:<file>: reason"; fi ;;
      *:*) r="${ex#*:}"; r="${r# }"; [ -n "$r" ] || drift .rust-guardrails/config.toml "exception $ex has no reason" ;;
      *) drift .rust-guardrails/config.toml "exception $ex must be lint: reason" ;;
    esac
  done <<EOF
$EXCEPTIONS
EOF


  # Which manifest holds the lints for each member (own [lints] or the workspace's).
  while IFS= read -r manifest; do
    if grep -Eq '^[[:space:]]*lints[[:space:]]*=[[:space:]]*\{[^}]*workspace[[:space:]]*=[[:space:]]*true|^[[:space:]]*lints\.workspace[[:space:]]*=[[:space:]]*true' "$manifest" ||
      awk '/^[ \t]*\[lints\][ \t]*$/ {s=1; next} /^[ \t]*\[/ {s=0} s && /^[ \t]*workspace[ \t]*=[ \t]*true/ {f=1} END {exit !f}' "$manifest"; then
      holder="$ROOT/Cargo.toml|workspace.lints"
    else
      holder="$manifest|lints"
    fi
    case "
$holders
" in *"
$holder
"*) ;; *) holders="$holders
$holder" ;; esac
  done <<EOF
$(printf '%s' "$META" | jq -r '.packages[].manifest_path')
EOF

  while IFS= read -r h; do
    [ -n "$h" ] || continue
    manifest="${h%|*}" prefix="${h##*|}"
    # name level priority, for every entry in [<prefix>.rust] / [<prefix>.clippy]
    lints="$(awk -v p="$prefix" '
      # TOML multi-line strings can hold text that looks like a table; skip them.
      { n = gsub(/"""/, "&"); m = gsub(/\047\047\047/, "&"); was = instr; if (n % 2) instr = !instr; if (m % 2) instr = !instr }
      was || instr { next }
      /^[ \t]*\[/ { s = ($0 ~ "^[ \t]*\\[" p "\\.(rust|clippy)\\][ \t]*$"); next }
      s && /^[ \t]*[a-z0-9_]+[ \t]*=/ {
        name = $0; sub(/[ \t]*=.*/, "", name); gsub(/[ \t]/, "", name)
        rest = $0; sub(/^[^=]*=/, "", rest)
        lvl = ""; if (match(rest, /"(allow|warn|deny|forbid|expect)"/)) lvl = substr(rest, RSTART + 1, RLENGTH - 2)
        pr = 0; if (match(rest, /priority[ \t]*=[ \t]*-?[0-9]+/)) { pr = substr(rest, RSTART, RLENGTH); sub(/.*=[ \t]*/, "", pr) }
        print name, lvl, pr
      }' "$manifest")"
    for lint in $REQUIRED_LINTS; do
      printf '%s\n' "$EXCEPTIONS" | grep -q "^$lint:" && continue
      level="$(printf '%s\n' "$lints" | awk -v l="$lint" '$1 == l { print $2; exit }')"
      case "$level" in
        warn | deny | forbid) ;;
        "") drift "$(relroot "$manifest")" "$lint missing from [$prefix]" ;;
        *) drift "$(relroot "$manifest")" "$lint set to $level in [$prefix]; keep warn, or add an exception with a reason" ;;
      esac
    done
    for name in $LINT_GROUPS; do
      level="$(printf '%s\n' "$lints" | awk -v l="$name" '$1 == l { print $2; exit }')"
      [ "$level" = allow ] && drift "$(relroot "$manifest")" "lint group $name set to allow in [$prefix] silences the shipped lints"
    done
    # A positive-priority allow on any lint overrides the warn levels above it.
    printf '%s\n' "$lints" | awk '$2 == "allow" && $3 > 0 { print $1 }' | while IFS= read -r name; do
      drift "$(relroot "$manifest")" "$name = allow with priority > 0 in [$prefix] overrides the shipped lints"
    done
  done <<EOF
$holders
EOF

  # rust-version below 1.81 disables #[expect] and the allow_attributes lint.
  printf '%s' "$META" | jq -r '.packages[] | select(.rust_version != null) | "\(.manifest_path)|\(.rust_version)"' |
    while IFS='|' read -r manifest r; do
      case "$r" in 1.[0-9] | 1.[0-9].* | 1.[0-7][0-9] | 1.[0-7][0-9].* | 1.80 | 1.80.*)
        add_finding drift guardrails_msrv "$(relroot "$manifest")" 0 "rust-version $r < 1.81: #[expect] and allow_attributes do not work" advisory ;;
      esac
    done

  # Source-level switches: allows of lint groups or of the allow lints, and cfg(clippy)
  # escapes. Each attribute is joined across lines and matched without whitespace.
  if git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
    files="$(cd "$ROOT" && git -c core.quotePath=false ls-files -co --exclude-standard -- '*.rs')"
  else
    files="$(cd "$ROOT" && find . -name target -prune -o -name '*.rs' -type f -print | sed 's|^\./||')"
  fi
  scan="$(mktemp "$RUN/scan.XXXXXX")"
  while IFS= read -r src; do
    [ -n "$src" ] && [ -f "$ROOT/$src" ] || continue
    if is_generated "$src"; then
      head -n 10 "$ROOT/$src" | grep -qi 'generated' ||
        drift .rust-guardrails/config.toml "generated glob matches $src, which has no @generated header; narrow the glob"
      continue
    fi
    printf '%s\n' "$SOURCE_EXCEPTIONS" | grep -qxF "$src" && continue
    printf '%s\n' "$src" >>"$scan"
  done <<EOF
$files
EOF
  if [ -s "$scan" ]; then
    (cd "$ROOT" && tr '\n' '\000' <"$scan" | xargs -0 awk '
      function check(b, ln,   t) {
        t = b; gsub(/[ \t]/, "", t)
        if (t ~ /^#!?\[(allow|expect)\(/ && t ~ /[(,](warnings|clippy::(all|restriction|pedantic|nursery|style|complexity|correctness|suspicious|perf|allow_attributes|allow_attributes_without_reason))[,)]/) hit(ln)
        else if (t ~ /^#!?\[cfg(_attr)?\(/ && t ~ /not\(clippy\)/) hit(ln)
        else if (t ~ /^#!?\[cfg_attr\(/ && t ~ /[(,]clippy[,)]/) hit(ln)
      }
      function hit(ln) { print FILENAME "\t" ln }
      FNR == 1 { inattr = 0; instr = 0 }
      {
        line = $0
        if (!inattr) sub(/(^|[ \t])\/\/.*$/, "", line)
        i = 1; n = length(line)
        while (i <= n) {
          if (!inattr) {
            if (!match(substr(line, i), /#!?\[/)) break
            i += RSTART - 1; inattr = 1; depth = 0; buf = ""; start = FNR; instr = 0
          }
          c = substr(line, i, 1); buf = buf c
          if (c == "\"") instr = !instr
          else if (!instr && c == "[") depth++
          else if (!instr && c == "]") { depth--; if (depth == 0) { check(buf, start); inattr = 0 } }
          i++
        }
        if (inattr) buf = buf " "
      }') >"$scan.hits"
    while IFS="$(printf '\t')" read -r src line; do
      drift "$src" "attribute switches lints off for clippy (lint groups, allow_attributes or cfg(clippy)); if it is legitimate, add exception source:$src: reason" "$line"
    done <"$scan.hits"
  fi

  # rustflags that allow or cap lints: env and every cargo config cargo would read here.
  for v in RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS; do
    eval "val=\${$v:-}"
    # shellcheck disable=SC2154 # set by eval
    case "$val" in *-A* | *--allow* | *--cap-lints*) drift "env $v" "$v allows or caps lints: $val" ;; esac
  done
  dir="$ROOT"
  while :; do
    for cfgf in "$dir/.cargo/config.toml" "$dir/.cargo/config"; do
      [ -f "$cfgf" ] || continue
      grep -nE '(["'"'"' ]|^)(-A|--allow|--cap-lints)' "$cfgf" | while IFS=: read -r line _; do
        drift "$(relroot "$cfgf")" "rustflags allow or cap lints" "$line"
      done
    done
    [ "$dir" = / ] && break
    dir="$(dirname "$dir")"
  done

  if step_has_findings drift; then add_step drift fail; else add_step drift pass; fi
}

step_test() {
  local log="$LOGS/test.log" rc has_lib
  if [ "$TEST_RUNNER" = nextest ]; then
    if ! command -v cargo-nextest >/dev/null 2>&1; then
      add_finding test guardrails_setup .rust-guardrails/config.toml 0 "test_runner is nextest but cargo-nextest is not installed; run .rust-guardrails/install-tools.sh" hard
      add_step test fail; return
    fi
    progress "tests (cargo nextest)"
    (cd "$ROOT" && cargo nextest run --workspace --no-fail-fast --no-tests=pass --hide-progress-bar \
      --status-level fail --final-status-level fail) >"$log" 2>&1
    rc=$?
    grep -E '^[[:space:]]+FAIL \[' "$log" | sed -E 's/^[[:space:]]+FAIL \[[^]]*\][[:space:]]*//' | sort -u |
      while IFS= read -r t; do add_finding test test_failed "" 0 "$t" hard; done
    has_lib="$(printf '%s' "$META" | jq '[.packages[].targets[].kind[]] | index("lib") != null')"
    if [ "$has_lib" = true ]; then
      progress "doctests (cargo test --doc)"
      (cd "$ROOT" && cargo test --workspace --doc) >>"$log" 2>&1 || rc=1
    fi
  else
    progress "tests (cargo test)"
    (cd "$ROOT" && cargo test --workspace --no-fail-fast) >"$log" 2>&1
    rc=$?
  fi
  grep -E '^test .* \.\.\. FAILED$' "$log" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' | sort -u |
    while IFS= read -r t; do add_finding test test_failed "" 0 "$t" hard; done
  if [ "$rc" != 0 ]; then
    step_has_findings test || add_finding test test_failed "" 0 "test run failed: $(tail_note "$log")" hard
    add_step test fail
  else
    add_step test pass
  fi
}

step_deny() {
  local log="$LOGS/deny.log" rc
  if ! command -v cargo-deny >/dev/null 2>&1; then add_step deny skipped "cargo-deny not installed; run .rust-guardrails/install-tools.sh"; return; fi
  [ -f "$ROOT/deny.toml" ] || { add_step deny skipped "no deny.toml"; return; }
  progress "cargo deny"
  (cd "$ROOT" && cargo deny --format json --log-level error check) >"$log" 2>&1
  rc=$?
  # Workspace crates are the project itself: an unpublished app needs no license.
  jq -Rc --argjson members "$MEMBER_NAMES" '
    fromjson? | select(.type == "diagnostic") | .fields | select(.severity == "error")
    | select((.code == "unlicensed" and ((.graphs[0].Krate.name // "") as $n | $members | index($n) != null)) | not)
    | {step: "deny", lint: ("deny::" + (.code // "error")), file: "Cargo.lock", line: 0,
       message: ((((.graphs // [])[0].Krate // null) | if . then "\(.name) \(.version): " else "" end)
         + (.message // "")
         + ([(.labels // [])[] | .span | select(. != null and . != "")] | unique | if length > 0 then " (" + join(", ") + ")" else "" end)
         | .[0:200]),
       kind: "normal"}' "$log" >>"$FINDINGS"
  if step_has_findings deny; then add_step deny fail
  elif [ "$rc" != 0 ] && ! grep -q '"type":"diagnostic"' "$log"; then
    add_finding deny deny::error deny.toml 0 "cargo deny failed: $(tail_note "$log")" hard; add_step deny fail
  else add_step deny pass; fi
}

step_machete() {
  local log="$LOGS/machete.log" rc manifest=""
  if ! command -v cargo-machete >/dev/null 2>&1; then add_step machete skipped "cargo-machete not installed; run .rust-guardrails/install-tools.sh"; return; fi
  progress "cargo machete"
  # --with-metadata resolves renamed lib names (package foo-rs, lib foo); without it they look unused.
  (cd "$ROOT" && cargo machete --with-metadata) >"$log" 2>&1
  rc=$?
  while IFS= read -r line; do
    case "$line" in
      *" -- "*) manifest="${line##* -- }"; manifest="${manifest%:}"; manifest="${manifest#./}"; manifest="$(relroot "$manifest")" ;;
      "	"*) add_finding machete unused_dependency "$manifest" 0 "unused dependency ${line#	}" ;;
    esac
  done <"$log"
  if step_has_findings machete; then add_step machete fail
  elif [ "$rc" != 0 ]; then add_finding machete guardrails_setup "" 0 "cargo machete failed: $(tail_note "$log")" hard; add_step machete fail
  else add_step machete pass; fi
}

# lock_has NAME [MIN]: Cargo.lock resolves NAME, at version >= MIN (major.minor) when given.
lock_has() {
  [ -f "$ROOT/Cargo.lock" ] || return 1
  awk -v n="$1" -v min="${2:-}" '
    $0 == "name = \"" n "\"" {
      getline v; gsub(/version = |"/, "", v); split(v, a, "."); split(min, m, ".")
      if (min == "" || a[1] + 0 > m[1] + 0 || (a[1] + 0 == m[1] + 0 && a[2] + 0 >= m[2] + 0)) f = 1
    }
    END { exit !f }' "$ROOT/Cargo.lock"
}

# Builtin rules apply only when their "# requires: crate [>= x.y]" line holds for
# this Cargo.lock, so adding a dependency later turns its rules on.
step_astgrep() {
  local log="$LOGS/ast-grep.jsonl" rc r req name min n=0
  SG_RULES="$RUN/sg/rules"; mkdir -p "$SG_RULES"
  for r in "$SELF_DIR"/rules/*.yml "$SELF_DIR"/rules/*.yaml; do
    [ -f "$r" ] && cp "$r" "$SG_RULES/" && n=$((n + 1))
  done
  for r in "$SELF_DIR"/builtin-rules/*.yml; do
    [ -f "$r" ] || continue
    req="$(sed -n 's/^# requires: *//p' "$r" | head -n 1)"
    name="${req%% *}"; min=""
    case "$req" in *">="*) min="${req##*>=}"; min="${min# }" ;; esac
    if [ -z "$name" ] || lock_has "$name" "$min"; then cp "$r" "$SG_RULES/builtin-$(basename "$r")"; n=$((n + 1)); fi
  done
  if [ "$n" = 0 ]; then add_step ast-grep skipped "no rules apply (none in .rust-guardrails/rules/, no builtin rule matches Cargo.lock)"; return; fi
  command -v ast-grep >/dev/null 2>&1 || { add_step ast-grep skipped "ast-grep not installed; run .rust-guardrails/install-tools.sh"; return; }
  printf 'ruleDirs:\n  - rules\n' >"$RUN/sg/sgconfig.yml"
  progress "ast-grep rules ($n)"
  (cd "$ROOT" && ast-grep scan -c "$RUN/sg/sgconfig.yml" --json=stream) >"$log" 2>"$LOGS/ast-grep.log"
  rc=$?
  jq -c --arg gen "$GENERATED_RE" --arg root "$ROOT/" '
    {step: "ast-grep", lint: .ruleId, file: (.file | ltrimstr($root)), line: (.range.start.line + 1), message: ((.message // "") | .[0:200]), kind: "normal"}
    | select(($gen == "") or ((.file | test($gen)) | not))' "$log" >>"$FINDINGS" 2>/dev/null
  if step_has_findings ast-grep; then add_step ast-grep fail "$n rules"
  elif [ "$rc" != 0 ] && [ ! -s "$log" ]; then
    add_finding ast-grep guardrails_setup .rust-guardrails/rules 0 "ast-grep failed (bad rule file?): $(tail_note "$LOGS/ast-grep.log")" hard
    add_step ast-grep fail
  else add_step ast-grep pass "$n rules"; fi
}

# Mutation testing on the changed lines: each missed mutant is a code change that
# no test notices. Advisory: it guides test writing and never blocks.
step_mutants() {
  local log="$LOGS/mutants.log" diff="$RUN/mutants.diff" rc base="${BASE:-HEAD}" f n=0 total
  command -v cargo-mutants >/dev/null 2>&1 || { add_step mutants skipped "cargo-mutants not installed; run .rust-guardrails/install-tools.sh"; return; }
  git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 || { add_step mutants skipped "needs a git repository to find changed lines"; return; }
  git -C "$ROOT" rev-parse --verify -q "$base^{commit}" >/dev/null ||
    { add_finding mutants guardrails_setup "" 0 "unknown git ref $base" hard; add_step mutants fail; return; }
  # Tracked changes plus untracked files, paths relative to the Cargo root.
  (cd "$ROOT" && git diff --relative "$base" -- '*.rs') >"$diff"
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    (cd "$ROOT" && git diff --no-index -- /dev/null "$f") >>"$diff"
  done <<EOF
$(cd "$ROOT" && git -c core.quotePath=false ls-files --others --exclude-standard -- '*.rs')
EOF
  [ -s "$diff" ] || { add_step mutants pass "no Rust changes vs $base"; return; }
  progress "cargo mutants on Rust changes vs $base (one build and test run per mutant)"
  set --
  [ "$TEST_RUNNER" = nextest ] && set -- --test-tool=nextest
  (cd "$ROOT" && cargo mutants --in-diff "$diff" --no-shuffle -o "$RUN/mut" "$@") >"$log" 2>&1
  rc=$?
  case "$rc" in
    0 | 2 | 3) ;;
    4) add_finding mutants test_failed "" 0 "tests fail before any mutation; fix them first (check.sh)" hard; add_step mutants fail; return ;;
    *) add_finding mutants guardrails_setup "" 0 "cargo mutants failed: $(tail_note "$log")" hard; add_step mutants fail; return ;;
  esac
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    f="${line%%:*}"; rest="${line#*:}"; ln="${rest%%:*}"
    is_generated "$f" && continue
    n=$((n + 1))
    add_finding mutants mutant_missed "$f" "$ln" "tests still pass after: ${line#*: }" advisory
  done <"$RUN/mut/mutants.out/missed.txt"
  total="$(sed -n 's/^\([0-9][0-9]*\) mutants tested.*/\1/p' "$log" | tail -n 1)"
  add_step mutants "$([ "$n" = 0 ] && echo pass || echo fail)" "$n missed of $total mutants"
}

# Blocking: hard always, advisory never; otherwise enforce mode, or the lint
# (or "deny" for deny::*) is listed in `enforced`.
finalize() {
  jq -sc --arg mode "$MODE" --argjson enforced "$ENFORCED_JSON" '
    unique_by([.step, .lint, .file, .line, .message])
    | map(.lint as $l | .blocking = (
        if .kind == "hard" then true elif .kind == "advisory" then false
        elif $mode == "enforce" then true
        else (($enforced | index($l)) != null) or (($l | startswith("deny::")) and (($enforced | index("deny")) != null))
        end))' "$FINDINGS"
}

# ---------- report (TOON) ----------
report() { # $1 findings.json  $2 steps.json  $3 source command
  TJQ -r --arg source "$3" --arg mode "$MODE" --argjson exc "$EXCEPTION_COUNT" --argjson gen "$GENERATED_JSON" \
    --arg lint "$LINT_FILTER" --arg path "$PATH_FILTER" --argjson limit "$LIMIT" \
    --arg out "$(relroot "$OUT_DIR")" --slurpfile steps "$2" '
    include "toon";
    . as $all
    | ($all | map(select(.blocking))) as $blk
    | ($all | map(select(($lint == "" or .lint == $lint) and ($path == "" or (.file | startswith($path)))))) as $sel
    | ($sel | sort_by((.blocking | not), .lint, .file, .line)) as $sorted
    | (if $limit == 0 then $sorted else $sorted[0:$limit] end) as $shown
    | ([if $lint != "" then "lint=\($lint)" else empty end, if $path != "" then "path=\($path)" else empty end] | join(" ")) as $filter
    | kv("check"; if ($blk | length) == 0 then "pass" else "fail" end),
      kv("source"; $source), kv("mode"; $mode), kv("exceptions"; $exc), ($gen | inline("generated")),
      (if ($steps[0] | length) > 0 then ($steps[0] | table("steps"; ["step", "status", "note"])) else empty end),
      kv("total"; $all | length), kv("blocking"; $blk | length),
      (if $filter != "" then kv("filter"; $filter), kv("matching"; $sel | length) else empty end),
      kv("shown"; $shown | length),
      ($shown | map(.line = (if .line == 0 then "" else .line end)) | table("findings"; ["lint", "file", "line", "message"])),
      (if ($sel | length) > 0 then
        ($sel | group_by(.lint) | map({lint: .[0].lint, count: length, blocking: (map(select(.blocking)) | length)})
         | sort_by(-.count) | table("by_lint"; ["lint", "count", "blocking"]))
       else empty end),
      (if $source == "mutants" then
        ([ (if ($all | length) > 0 then "Each row is a change no test noticed: add a test that fails on it, then rerun `check.sh mutants`" else empty end),
           "Full report: \($out)/mutants.toon, mutant diffs: \($out)/logs/mutants.log" ] | map({hint: .}) | table("help"; ["hint"]))
       else
      ([ (if ($sel | length) > ($shown | length) then "Run `.rust-guardrails/check.sh findings --limit 0` to show all \($sel | length)" else empty end),
         (if ($all | length) > 0 then "Run `.rust-guardrails/check.sh findings --lint <lint>` or `--path <dir>` for one slice" else empty end),
         (if $mode == "audit" and ($all | length) > 0 then "After fixing a batch, run `.rust-guardrails/check.sh ratchet`" else empty end),
         (if ($all | length) > 0 then "Full report: \($out)/findings.toon, logs: \($out)/logs/" else empty end)
       ] | map({hint: .}) | if length > 0 then table("help"; ["hint"]) else empty end)
      end)
  ' "$1"
}

if [ "$CMD" = findings ]; then
  [ -f "$OUT_DIR/findings.json" ] || fail_setup "no report yet" "run .rust-guardrails/check.sh first"
  report "$OUT_DIR/findings.json" "$OUT_DIR/steps.json" "$(cat "$OUT_DIR/source" 2>/dev/null || echo unknown)"
  jq -e 'map(select(.blocking)) | length == 0' "$OUT_DIR/findings.json" >/dev/null
  exit $?
fi

if [ "$CMD" = mutants ]; then
  step_mutants
  finalize >"$RUN/findings.json"
  jq -sc . "$STEPS" >"$RUN/steps.json"
  ( LIMIT=0 LINT_FILTER="" PATH_FILTER=""; report "$RUN/findings.json" "$RUN/steps.json" mutants ) >"$OUT_DIR/mutants.toon"
  [ -f "$LOGS/mutants.log" ] && cp "$LOGS/mutants.log" "$OUT_DIR/logs/mutants.log"
  report "$RUN/findings.json" "$RUN/steps.json" mutants
  jq -e 'map(select(.blocking)) | length == 0' "$RUN/findings.json" >/dev/null
  exit $?
fi

run_cmd="$CMD"
[ "$CMD" = ratchet ] && run_cmd=all
if [ "$CMD" = ratchet ] && [ "$MODE" != audit ]; then
  echo "error: ratchet only applies in audit mode (mode is $MODE)"; exit 1
fi
step_fmt
step_clippy
step_drift
if [ "$run_cmd" = all ]; then
  step_test
  step_deny
  step_machete
  step_astgrep
fi

finalize >"$RUN/findings.json"
jq -sc . "$STEPS" >"$RUN/steps.json"
printf '%s' "$run_cmd" >"$RUN/source"
( LIMIT=0 LINT_FILTER="" PATH_FILTER=""; report "$RUN/findings.json" "$RUN/steps.json" "$run_cmd" ) >"$RUN/findings.toon"
for f in findings.json steps.json source findings.toon; do mv -f "$RUN/$f" "$OUT_DIR/$f"; done
rm -rf "$OUT_DIR/logs.old"; mv "$OUT_DIR/logs" "$OUT_DIR/logs.old" 2>/dev/null; mv "$LOGS" "$OUT_DIR/logs"; rm -rf "$OUT_DIR/logs.old"

if [ "$CMD" = ratchet ]; then
  if jq -e 'map(select(.lint | test("^(compile_error|cargo|E[0-9]{4})$"))) | length > 0' "$OUT_DIR/findings.json" >/dev/null; then
    echo "error: the project does not compile, so no check can be measured"
    echo "help: fix compile errors (check.sh fast), then rerun check.sh ratchet"
    exit 1
  fi
  # A skipped step measured nothing: never enforce it, never switch to enforce.
  skipped=" $(jq -r '[.[] | select(.status == "skipped" and (.note | startswith("no rules") | not)) | .step] | join(" ")' "$OUT_DIR/steps.json") "
  rules="" extra=""
  case "$skipped" in *" ast-grep "*) ;; *) rules="$(cat "$RUN"/sg/rules/*.yml "$RUN"/sg/rules/*.yaml 2>/dev/null | awk '/^id:/ { print $2 }')" ;; esac
  case "$skipped" in *" deny "*) ;; *) extra="$extra deny" ;; esac
  case "$skipped" in *" machete "*) ;; *) extra="$extra unused_dependency" ;; esac
  skip_note="$(printf '%s' "$skipped" | sed 's/^ *//; s/ *$//')"
  # shellcheck disable=SC2086 # word lists on purpose
  enforced="$(printf '%s\n' $REQUIRED_LINTS rustfmt $extra $rules | jq -R . |
    jq -sc --slurpfile f "$OUT_DIR/findings.json" --argjson prev "$ENFORCED_JSON" '
      ($f[0] | map(.lint) | unique) as $hit
      | map(select(. as $l | ($hit | index($l)) == null and (($l != "deny") or ($hit | map(startswith("deny::")) | any | not))))
      | . + $prev | unique')"
  cfg_set enforced "$(printf '%s' "$enforced" | jq -r 'map("\"" + . + "\"") | "[" + join(", ") + "]"')"
  left="$(jq 'map(select(.kind != "advisory")) | length' "$OUT_DIR/findings.json")"
  [ "$left" = 0 ] && [ -z "$skip_note" ] && cfg_set mode '"enforce"'
  TJQ -rn --argjson n "$(printf '%s' "$enforced" | jq length)" --argjson left "$left" --arg skip "$skip_note" '
    include "toon";
    kv("ratchet"; "done"), kv("mode"; if $left == 0 and $skip == "" then "enforce" else "audit" end), kv("enforced"; $n), kv("findings_left"; $left),
    (if $skip != "" then kv("not_measured"; $skip) else empty end),
    ([ (if $skip != "" then "Steps \($skip) were skipped: run .rust-guardrails/install-tools.sh, then rerun ratchet" else empty end),
       (if $left > 0 then "Fix the next lint, then rerun `.rust-guardrails/check.sh ratchet`"
        elif $skip == "" then "Every check is at zero: the project now runs in enforce mode; in CI run `check.sh all --require-mode enforce`"
        else empty end) ]
     | map({hint: .}) | table("help"; ["hint"]))'
  exit 0
fi

report "$OUT_DIR/findings.json" "$OUT_DIR/steps.json" "$run_cmd"
jq -e 'map(select(.blocking)) | length == 0' "$OUT_DIR/findings.json" >/dev/null
