#!/usr/bin/env bash
# rust-guardrails check: the single quality gate for this Rust project.
# Output is TOON on stdout; progress goes to stderr; logs in target/rust-guardrails/.
#
# Usage: check.sh [all|fast|findings] [flags]
#   all (default)  fmt, clippy, lint drift, tests, cargo-deny, cargo-machete, ast-grep
#   fast           fmt, clippy, lint drift (pre-commit)
#   findings       list findings from the last run, without rebuilding
# Flags:
#   --lint NAME    only findings of this lint/rule (findings, all, fast)
#   --path PREFIX  only findings under this path prefix
#   --limit N      rows to print (default 20, 0 = all)
#   -h, --help     this help;  -V, --version  print version
# Exit: 0 = no blocking findings, 1 = blocking findings or setup error, 2 = usage error.
set -uo pipefail

VERSION="0.1.0"
SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF_DIR/.." && pwd)"
CFG="$SELF_DIR/config.toml"
GUARDRAILS_HOME="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
PATH="$GUARDRAILS_HOME/bin:$PATH"
export PATH

usage() { sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; }

CMD=all LINT_FILTER="" PATH_FILTER="" LIMIT=20
while [ $# -gt 0 ]; do
  case "$1" in
    all | fast | findings) CMD="$1" ;;
    --lint) [ $# -ge 2 ] || { echo "error: --lint needs a value"; exit 2; }; LINT_FILTER="${2#clippy::}"; shift ;;
    --path) [ $# -ge 2 ] || { echo "error: --path needs a value"; exit 2; }; PATH_FILTER="${2#./}"; shift ;;
    --limit)
      [ $# -ge 2 ] || { echo "error: --limit needs a value"; exit 2; }
      case "$2" in '' | *[!0-9]*) echo "error: --limit must be a number"; exit 2 ;; esac
      LIMIT="$2"; shift ;;
    -h | --help) usage; exit 0 ;;
    -V | -v | --version) echo "$VERSION"; exit 0 ;;
    *)
      echo "error: unknown argument $1"
      echo "help: check.sh [all|fast|findings] [--lint NAME] [--path PREFIX] [--limit N]"
      exit 2 ;;
  esac
  shift
done

fail_setup() {
  echo "error: $1"
  [ -n "${2:-}" ] && echo "help: $2"
  exit 1
}

command -v cargo >/dev/null 2>&1 || fail_setup "cargo not found" "install Rust from https://rustup.rs"
command -v jq >/dev/null 2>&1 || fail_setup "jq not found" "run $SELF_DIR/install-tools.sh"
[ -f "$ROOT/Cargo.toml" ] || fail_setup "no Cargo.toml at $ROOT" "check.sh must live in <project>/.rust-guardrails/"
[ -f "$CFG" ] || fail_setup "missing $CFG" "run the rust-guardrails setup.sh in this project"
META="$(cd "$ROOT" && cargo metadata --no-deps --format-version 1 2>/dev/null)" ||
  fail_setup "cargo metadata failed" "run cargo metadata in $ROOT to see why"
OUT_DIR="$(printf '%s' "$META" | jq -r .target_directory)/rust-guardrails"
MEMBER_NAMES="$(printf '%s' "$META" | jq -c '[.packages[].name]')"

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

MODE="$(cfg_str mode)"
case "$MODE" in audit | enforce) ;; *) fail_setup "mode must be \"audit\" or \"enforce\" in $CFG (got \"$MODE\")" ;; esac

# glob (src/**/gen/*.rs) -> anchored ERE
glob_to_regex() {
  printf '%s' "$1" | sed -e 's/[.+()^$|{}]/\\&/g' -e 's/\*\*\//<DS>/g' -e 's/\*\*/<D>/g' -e 's/\*/[^\/]*/g' \
    -e 's/?/[^\/]/g' -e 's/<DS>/(.*\/)?/g' -e 's/<D>/.*/g'
}
GENERATED_RE=""
while IFS= read -r g; do
  [ -n "$g" ] || continue
  r="^$(glob_to_regex "$g")$"
  GENERATED_RE="${GENERATED_RE:+$GENERATED_RE|}$r"
done <<EOF
$(cfg_list generated)
EOF
ENFORCED_JSON="$(cfg_list enforced | jq -R . | jq -sc .)"

# ---------- TOON encoding (spec §7: quoting and escaping) ----------
# shellcheck disable=SC2016 # jq program, not shell
TOON_JQ='
def hex4: [(. / 4096 | floor) % 16, (. / 256 | floor) % 16, (. / 16 | floor) % 16, . % 16]
  | map("0123456789abcdef"[.:(. + 1)]) | join("");
def esc: [explode[] |
  if . == 92 then "\\\\" elif . == 34 then "\\\"" elif . == 10 then "\\n"
  elif . == 13 then "\\r" elif . == 9 then "\\t"
  elif . < 32 then "\\u" + hex4
  else [.] | implode end] | join("");
def tv:
  if type == "string" then
    if test("^$|^[ \\t]|[ \\t]$|^(true|false|null)$|^[+-]?[0-9]+(\\.[0-9]+)?([eE][+-]?[0-9]+)?$|[:\"\\\\\\[\\]{},]|[\u0001-\u001f]|^[-#]")
    then "\"" + esc + "\"" else . end
  elif type == "null" then "null"
  else tostring end;
def table($name; $fields):
  if length == 0 then "\($name)[0]:"
  else "\($name)[\(length)]{\($fields | join(","))}:", (.[] as $r | "  " + ([$fields[] as $f | $r[$f] | tv] | join(",")))
  end;
'

mkdir -p "$OUT_DIR/logs"
FINDINGS="$OUT_DIR/findings.jsonl"   # one JSON object per line while running
STEPS="$OUT_DIR/steps.jsonl"
progress() { echo "rust-guardrails: $*" >&2; }

# add_finding step lint file line message blocking(true/false)
add_finding() {
  jq -cn --arg step "$1" --arg lint "$2" --arg file "$3" --argjson line "${4:-0}" --arg message "$5" --argjson blocking "$6" \
    '{step: $step, lint: $lint, file: $file, line: $line, message: $message, blocking: $blocking}' >>"$FINDINGS"
}
add_step() { jq -cn --arg step "$1" --arg status "$2" --arg note "${3:-}" '{step: $step, status: $status, note: $note}' >>"$STEPS"; }

# In enforce mode every finding blocks. In audit mode only lints listed in `enforced` block.
lint_blocks() {
  [ "$MODE" = enforce ] && { echo true; return; }
  jq -n --argjson e "$ENFORCED_JSON" --arg l "$1" '$e | index($l) != null'
}

tail_note() { tail -n "${2:-5}" "$1" | tr '\n' ' ' | cut -c1-300; }

# ---------- steps ----------
step_fmt() {
  progress "fmt"
  local log="$OUT_DIR/logs/fmt.log" n=0 f b
  b="$(lint_blocks rustfmt)"
  if cargo fmt --all -- --check -l >"$log" 2>&1; then add_step fmt pass; return; fi
  while IFS= read -r f; do
    case "$f" in /*) f="${f#"$ROOT"/}" ;; esac
    [ -f "$ROOT/$f" ] || continue
    add_finding fmt rustfmt "$f" 0 "not formatted; run cargo fmt --all" "$b"; n=$((n + 1))
  done <"$log"
  if [ "$n" = 0 ]; then add_finding fmt rustfmt Cargo.toml 0 "cargo fmt failed: $(tail_note "$log")" true; fi
  add_step fmt fail
}

step_clippy() {
  progress "clippy (cargo clippy --workspace --all-targets)"
  local json="$OUT_DIR/logs/clippy.jsonl" log="$OUT_DIR/logs/clippy.log" rc
  (cd "$ROOT" && cargo clippy --workspace --all-targets --message-format=json >"$json" 2>"$log")
  rc=$?
  jq -c --arg gen "$GENERATED_RE" --arg mode "$MODE" --argjson enforced "$ENFORCED_JSON" '
    select(.reason == "compiler-message") | .message
    | select(.level == "warning" or .level == "error")
    | (.spans | map(select(.is_primary)) | first) as $s
    | select($s != null)
    | ((.code.code // "") | sub("^clippy::"; "")) as $code
    | {step: "clippy",
       lint: (if $code == "" then "compile_error" else $code end),
       file: $s.file_name, line: $s.line_start,
       message: (.message | split("\n")[0] | .[0:160]),
       level: .level}
    | select(($gen == "") or ((.file | test($gen)) | not))
    | .lint as $l | .blocking = (.level == "error" or $mode == "enforce" or ($enforced | index($l) != null))
    | del(.level)
  ' "$json" >"$OUT_DIR/clippy-findings.jsonl" ||
    add_finding clippy guardrails_internal "" 0 "could not parse clippy output (jq failed); see $json" true
  jq -sc 'unique_by([.lint, .file, .line, .message]) | .[]' "$OUT_DIR/clippy-findings.jsonl" >>"$FINDINGS"
  if [ "$rc" != 0 ] && ! grep -q '"level":"error"' "$json"; then
    add_finding clippy cargo Cargo.toml 0 "cargo clippy failed: $(tail_note "$log")" true
  fi
  if [ "$rc" != 0 ] || grep -q '"step":"clippy"' "$FINDINGS"; then add_step clippy fail; else add_step clippy pass; fi
}

# Every lint in the shipped set must stay enabled (warn/deny/forbid), unless it is
# listed in `exceptions` as "lint: reason". Catches agents weakening the gate.
step_drift() {
  progress "lint drift"
  local before members manifest holder rel lints lint level exceptions n=0
  before=$(wc -l <"$FINDINGS")
  exceptions="$(cfg_list exceptions)"
  while IFS= read -r ex; do
    [ -n "$ex" ] || continue
    case "$ex" in *:*) r="${ex#*:}"; r="${r# }"; [ -n "$r" ] || add_finding drift guardrails_drift .rust-guardrails/config.toml 0 "exception \"$ex\" has no reason" true ;;
      *) add_finding drift guardrails_drift .rust-guardrails/config.toml 0 "exception \"$ex\" must be \"lint: reason\"" true ;; esac
  done <<EOF
$exceptions
EOF
  members="$(printf '%s' "$META" | jq -r '.packages[].manifest_path')"
  [ -n "$members" ] || { add_finding drift guardrails_drift Cargo.toml 0 "cargo metadata failed" true; add_step drift fail; return; }
  while IFS= read -r manifest; do
    rel="${manifest#"$ROOT"/}"
    if awk '/^\[lints\][ \t]*$/ {s=1; next} /^\[/ {s=0} s && /^[ \t]*workspace[ \t]*=[ \t]*true/ {f=1} END {exit !f}' "$manifest"; then
      holder="$ROOT/Cargo.toml" prefix="workspace.lints"
    else
      holder="$manifest" prefix="lints"
    fi
    lints="$(awk -v p="$prefix" '
      /^\[/ { s = ($0 ~ "^\\[" p "\\.(rust|clippy)\\]") ; next }
      s && /^[ \t]*[a-z0-9_]+[ \t]*=/ {
        name = $0; sub(/[ \t]*=.*/, "", name); gsub(/[ \t]/, "", name)
        lvl = $0; sub(/^[^=]*=/, "", lvl)
        if (match(lvl, /"(allow|warn|deny|forbid|expect)"/)) print name, substr(lvl, RSTART + 1, RLENGTH - 2)
      }' "$holder")"
    while IFS= read -r lint; do
      [ -n "$lint" ] || continue
      if printf '%s\n' "$exceptions" | grep -q "^$lint:"; then continue; fi
      level="$(printf '%s\n' "$lints" | awk -v l="$lint" '$1 == l { print $2; exit }')"
      case "$level" in
        warn | deny | forbid) ;;
        "") add_finding drift guardrails_drift "${holder#"$ROOT"/}" 0 "$lint missing from [$prefix] (required by rust-guardrails; used by $rel)" true; n=$((n + 1)) ;;
        *) add_finding drift guardrails_drift "${holder#"$ROOT"/}" 0 "$lint set to $level; rust-guardrails requires warn (add an exception with a reason instead)" true; n=$((n + 1)) ;;
      esac
    done <<EOF
$(awk '/^\[/ {next} /^[ \t]*[a-z0-9_]+[ \t]*=/ { n = $0; sub(/[ \t]*=.*/, "", n); gsub(/[ \t]/, "", n); print n }' "$SELF_DIR/lints.toml")
EOF
  done <<EOF
$members
EOF
  if [ "$(wc -l <"$FINDINGS")" -gt "$before" ]; then add_step drift fail; else add_step drift pass; fi
}

step_test() {
  local log="$OUT_DIR/logs/test.log" rc has_lib
  local runner
  runner="$(cfg_str test_runner)"
  if [ "$runner" = nextest ] && ! command -v cargo-nextest >/dev/null 2>&1; then
    add_finding test guardrails_setup .rust-guardrails/config.toml 0 "test_runner is nextest but cargo-nextest is not installed; run .rust-guardrails/install-tools.sh" true
    add_step test fail; return
  fi
  if [ "$runner" = nextest ]; then
    progress "tests (cargo nextest)"
    (cd "$ROOT" && cargo nextest run --workspace --no-fail-fast --no-tests=pass --hide-progress-bar \
      --status-level fail --final-status-level fail >"$log" 2>&1)
    rc=$?
    grep -E '^[[:space:]]+FAIL \[' "$log" | sed -E 's/^[[:space:]]+FAIL \[[^]]*\][[:space:]]*//' | sort -u |
      while IFS= read -r t; do add_finding test test_failed "" 0 "$t" true; done
    has_lib="$(printf '%s' "$META" | jq '[.packages[].targets[].kind[]] | index("lib") != null')"
    if [ "$has_lib" = true ]; then
      progress "doctests (cargo test --doc)"
      (cd "$ROOT" && cargo test --workspace --doc >>"$log" 2>&1) || rc=1
    fi
  else
    progress "tests (cargo test)"
    (cd "$ROOT" && cargo test --workspace --no-fail-fast >"$log" 2>&1)
    rc=$?
  fi
  grep -E '^test .* \.\.\. FAILED$' "$log" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' | sort -u |
    while IFS= read -r t; do add_finding test test_failed "" 0 "$t" true; done
  if [ "$rc" != 0 ]; then
    grep -q '"step":"test"' "$FINDINGS" || add_finding test test_failed "" 0 "test run failed: $(tail_note "$log")" true
    add_step test fail
  else
    add_step test pass
  fi
}

step_deny() {
  local log="$OUT_DIR/logs/deny.log" rc b
  if ! command -v cargo-deny >/dev/null 2>&1; then add_step deny skipped "cargo-deny not installed; run .rust-guardrails/install-tools.sh"; return; fi
  [ -f "$ROOT/deny.toml" ] || { add_step deny skipped "no deny.toml"; return; }
  progress "cargo deny"
  (cd "$ROOT" && cargo deny --format json --log-level error check >"$log" 2>&1)
  rc=$?
  b="$(lint_blocks deny)"
  # Workspace crates are the project itself: an unpublished app needs no license.
  jq -Rc --argjson b "$b" --argjson members "$MEMBER_NAMES" '
    fromjson? | select(.type == "diagnostic") | .fields | select(.severity == "error")
    | select((.code == "unlicensed" and ((.graphs[0].Krate.name // "") as $n | $members | index($n) != null)) | not)
    | {step: "deny", lint: ("deny::" + (.code // "error")), file: "Cargo.lock", line: 0,
       message: ((((.graphs // [])[0].Krate // null) | if . then "\(.name) \(.version): " else "" end)
         + (.message // "")
         + ([(.labels // [])[] | .span | select(. != null and . != "")] | unique | if length > 0 then " (" + join(", ") + ")" else "" end)
         | .[0:160]),
       blocking: $b}' "$log" >>"$FINDINGS"
  if grep -q '"step":"deny"' "$FINDINGS"; then add_step deny fail
  elif [ "$rc" != 0 ] && ! grep -q '"type":"diagnostic"' "$log"; then
    add_finding deny deny::error deny.toml 0 "cargo deny failed: $(tail_note "$log")" true; add_step deny fail
  else add_step deny pass; fi
}

step_machete() {
  local log="$OUT_DIR/logs/machete.log" rc b manifest=""
  if ! command -v cargo-machete >/dev/null 2>&1; then add_step machete skipped "cargo-machete not installed"; return; fi
  progress "cargo machete"
  (cd "$ROOT" && cargo machete >"$log" 2>&1)
  rc=$?
  b="$(lint_blocks unused_dependency)"
  while IFS= read -r line; do
    case "$line" in
      *" -- "*) manifest="${line##* -- }"; manifest="${manifest%:}"; manifest="${manifest#./}"; manifest="${manifest#"$ROOT"/}" ;;
      "	"*) add_finding machete unused_dependency "$manifest" 0 "unused dependency ${line#	}" "$b" ;;
    esac
  done <"$log"
  if [ "$rc" != 0 ]; then add_step machete fail; else add_step machete pass; fi
}

step_astgrep() {
  local sg="$SELF_DIR/sgconfig.yml" log="$OUT_DIR/logs/ast-grep.jsonl"
  if ! ls "$SELF_DIR"/rules/*.yml >/dev/null 2>&1; then add_step ast-grep skipped "no rules in .rust-guardrails/rules/"; return; fi
  command -v ast-grep >/dev/null 2>&1 || { add_step ast-grep skipped "ast-grep not installed"; return; }
  progress "ast-grep rules"
  (cd "$ROOT" && ast-grep scan -c "$sg" --json=stream >"$log" 2>"$OUT_DIR/logs/ast-grep.log")
  jq -c --arg gen "$GENERATED_RE" --arg mode "$MODE" --argjson enforced "$ENFORCED_JSON" '
    {step: "ast-grep", lint: .ruleId, file: .file, line: (.range.start.line + 1), message: ((.message // "") | .[0:160])}
    | select(($gen == "") or ((.file | test($gen)) | not))
    | .lint as $l | .blocking = ($mode == "enforce" or ($enforced | index($l) != null))' "$log" >>"$FINDINGS"
  if grep -q '"step":"ast-grep"' "$FINDINGS"; then add_step ast-grep fail; else add_step ast-grep pass; fi
}

# ---------- report ----------
report() {
  # $1 = findings json array file, $2 = steps json array file (or empty), $3 = title
  jq -r --arg out "$(printf '%s' "$OUT_DIR" | sed "s|^$ROOT/||; s|^$HOME|~|")" --arg mode "$MODE" --arg lint "$LINT_FILTER" --arg path "$PATH_FILTER" --argjson limit "$LIMIT" \
    --slurpfile steps "$2" "$TOON_JQ"'
    (map(select(($lint == "" or .lint == $lint) and ($path == "" or (.file | startswith($path)))))) as $all
    | ($all | map(select(.blocking))) as $blk
    | ($all | sort_by((.blocking | not), .lint, .file, .line)) as $sorted
    | (if $limit == 0 then $sorted else $sorted[0:$limit] end) as $shown
    | "check: \(if ($blk | length) == 0 then "pass" else "fail" end)",
      "mode: \($mode)",
      (if ($steps[0] | length) > 0 then ($steps[0] | table("steps"; ["step", "status", "note"])) else empty end),
      "summary: \($all | length) findings, \($blk | length) blocking, showing \($shown | length)",
      ($shown | map(.line = (if .line == 0 then "" else .line end)) | table("findings"; ["lint", "file", "line", "message"])),
      (if ($all | length) > 0 then
        ($all | group_by(.lint) | map({lint: .[0].lint, count: length, blocking: (map(select(.blocking)) | length)})
         | sort_by(-.count) | table("by_lint"; ["lint", "count", "blocking"])),
        "help:",
        (if ($all | length) > ($shown | length) then "  Run `.rust-guardrails/check.sh findings --limit 0` to list all \($all | length)" else empty end),
        "  Run `.rust-guardrails/check.sh findings --lint <lint>` or `--path <dir>` for one slice",
        "  Full report: \($out)/findings.toon; logs: \($out)/logs/"
       else empty end)
  ' "$1"
}

FINAL_JSON="$OUT_DIR/findings.json"
STEPS_JSON="$OUT_DIR/steps.json"

if [ "$CMD" = findings ]; then
  [ -f "$FINAL_JSON" ] || fail_setup "no findings report yet" "run .rust-guardrails/check.sh first"
  echo '[]' >"$OUT_DIR/no-steps.json"
  report "$FINAL_JSON" "$OUT_DIR/no-steps.json"
  jq -e --arg lint "$LINT_FILTER" --arg path "$PATH_FILTER" \
    'map(select(.blocking and ($lint == "" or .lint == $lint) and ($path == "" or (.file | startswith($path))))) | length == 0' \
    "$FINAL_JSON" >/dev/null
  exit $?
fi

: >"$FINDINGS"
: >"$STEPS"
step_fmt
step_clippy
step_drift
if [ "$CMD" = all ]; then
  step_test
  step_deny
  step_machete
  step_astgrep
fi

jq -sc . "$FINDINGS" >"$FINAL_JSON"
jq -sc . "$STEPS" >"$STEPS_JSON"
# The full report, all rows, for agents that read files instead of running commands.
( LIMIT=0 LINT_FILTER="" PATH_FILTER=""; report "$FINAL_JSON" "$STEPS_JSON" ) >"$OUT_DIR/findings.toon"
report "$FINAL_JSON" "$STEPS_JSON"
jq -e 'map(select(.blocking)) | length == 0' "$FINAL_JSON" >/dev/null
