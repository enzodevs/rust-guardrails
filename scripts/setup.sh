#!/usr/bin/env bash
# rust-guardrails setup: make the Rust project in the current directory agent-ready.
# Idempotent: reruns update managed files and never overwrite project-owned ones.
#
# Usage: setup.sh [--mode auto|audit|enforce] [--ratchet] [--ci] [--no-install]
#   --mode MODE   auto (default): enforce if the project has zero findings, else audit
#   --ratchet     audit mode: start enforcing every lint that reached zero findings;
#                 switches to enforce when nothing is left
#   --ci          also write .github/workflows/rust-guardrails.yml
#   --no-install  skip installing tools (they must already be on PATH)
#   -h, --help    this help
# Exit: 0 = done, 1 = error, 2 = usage error.
set -uo pipefail

SKILL_DIR="$(cd "$(dirname "$0")/.." && pwd)"
T="$SKILL_DIR/templates"
GUARDRAILS_HOME="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
PATH="$GUARDRAILS_HOME/bin:$PATH"
export PATH

usage() { sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; }

MODE_ARG=auto RATCHET=0 CI=0 INSTALL=1
while [ $# -gt 0 ]; do
  case "$1" in
    --mode)
      [ $# -ge 2 ] || { echo "error: --mode needs auto, audit or enforce"; exit 2; }
      case "$2" in auto | audit | enforce) MODE_ARG="$2" ;; *) echo "error: --mode must be auto, audit or enforce (got $2)"; exit 2 ;; esac
      shift ;;
    --ratchet) RATCHET=1 ;;
    --ci) CI=1 ;;
    --no-install) INSTALL=0 ;;
    -h | --help) usage; exit 0 ;;
    *)
      echo "error: unknown flag $1"
      echo "help: setup.sh [--mode auto|audit|enforce] [--ratchet] [--ci] [--no-install]"
      exit 2 ;;
  esac
  shift
done

die() { echo "error: $1"; [ -n "${2:-}" ] && echo "help: $2"; exit 1; }
progress() { echo "rust-guardrails: $*" >&2; }

command -v cargo >/dev/null 2>&1 || die "cargo not found" "install Rust from https://rustup.rs"
ROOT_MANIFEST="$(cargo locate-project --workspace --message-format plain 2>/dev/null)" ||
  die "no Cargo project here ($(pwd))" "run setup.sh from inside a Rust project"
ROOT="$(dirname "$ROOT_MANIFEST")"
GR="$ROOT/.rust-guardrails"

if [ "$INSTALL" = 1 ]; then
  progress "installing tools"
  "$SKILL_DIR/scripts/install-tools.sh" >&2 || die "tool installation failed" "see the output above"
fi
command -v jq >/dev/null 2>&1 || die "jq not found" "rerun without --no-install"

ACTIONS=""
act() { ACTIONS="$ACTIONS$1,$2,$3
"; }
rel() { printf '%s' "${1#"$ROOT"/}"; }

# Copy a managed file (owned by rust-guardrails, refreshed on every run).
managed() {
  local src="$1" dst="$2"
  mkdir -p "$(dirname "$dst")"
  if [ -f "$dst" ] && cmp -s "$src" "$dst"; then act "$(rel "$dst")" unchanged managed
  elif [ -f "$dst" ]; then cp "$src" "$dst"; act "$(rel "$dst")" updated managed
  else cp "$src" "$dst"; act "$(rel "$dst")" created managed; fi
}

# Write a project-owned file only if it does not exist yet.
owned() {
  local src="$1" dst="$2" note="${3:-}"
  if [ -f "$dst" ]; then act "$(rel "$dst")" kept "${note:-exists; left untouched}"
  else mkdir -p "$(dirname "$dst")"; cp "$src" "$dst"; act "$(rel "$dst")" created ""; fi
}

META="$(cd "$ROOT" && cargo metadata --no-deps --format-version 1 2>/dev/null)" || die "cargo metadata failed" "run cargo metadata to see why"
MEMBERS="$(printf '%s' "$META" | jq -r '.packages[].manifest_path')"
MEMBER_COUNT="$(printf '%s\n' "$MEMBERS" | grep -c .)"
has_dep() { printf '%s' "$META" | jq -e --arg d "$1" '[.packages[].dependencies[].name] | index($d) != null' >/dev/null; }
ROOT_IS_PACKAGE=0
grep -q '^\[package\]' "$ROOT_MANIFEST" && ROOT_IS_PACKAGE=1

# ---------- managed files in .rust-guardrails/ ----------
managed "$SKILL_DIR/scripts/check.sh" "$GR/check.sh"
managed "$SKILL_DIR/scripts/install-tools.sh" "$GR/install-tools.sh"
managed "$T/lints.toml" "$GR/lints.toml"
managed "$T/sgconfig.yml" "$GR/sgconfig.yml"
managed "$T/rules-README.md" "$GR/rules/README.md"
chmod +x "$GR/check.sh" "$GR/install-tools.sh"

# ---------- [lints] ----------
lint_block() {
  # $1 = table prefix: lints | workspace.lints
  printf '\n# rust-guardrails lints (see .rust-guardrails/lints.toml for the reasons and sources)\n'
  sed -e '/^#/d' -e "s/^\[rust\]/[$1.rust]/" -e "s/^\[clippy\]/[$1.clippy]/" "$T/lints.toml"
}
if [ "$MEMBER_COUNT" -gt 1 ] || [ "$ROOT_IS_PACKAGE" = 0 ]; then
  if grep -q '^\[workspace\.lints' "$ROOT_MANIFEST"; then
    act Cargo.toml kept "[workspace.lints] exists; check.sh drift lists anything missing"
  else
    lint_block workspace.lints >>"$ROOT_MANIFEST"; act Cargo.toml updated "added [workspace.lints]"
  fi
  while IFS= read -r m; do
    if grep -q '^\[lints' "$m"; then act "$(rel "$m")" kept "[lints] exists"
    else printf '\n[lints]\nworkspace = true\n' >>"$m"; act "$(rel "$m")" updated "[lints] workspace = true"; fi
  done <<EOF
$MEMBERS
EOF
else
  if grep -q '^\[lints' "$ROOT_MANIFEST"; then
    act Cargo.toml kept "[lints] exists; check.sh drift lists anything missing"
  else
    lint_block lints >>"$ROOT_MANIFEST"; act Cargo.toml updated "added [lints]"
  fi
fi

# ---------- clippy.toml ----------
if [ -f "$ROOT/clippy.toml" ] || [ -f "$ROOT/.clippy.toml" ]; then
  act clippy.toml kept "exists; compare with templates/clippy.toml"
else
  cp "$T/clippy.toml" "$ROOT/clippy.toml"
  if has_dep tokio; then
    cat >>"$ROOT/clippy.toml" <<'EOF'

# Blocking calls stall the async runtime.
disallowed-methods = [
  { path = "std::thread::sleep", reason = "blocks the tokio runtime; use tokio::time::sleep" },
]
EOF
  fi
  act clippy.toml created ""
fi

# ---------- other project-owned files ----------
owned "$T/deny.toml" "$ROOT/deny.toml"
if [ -f "$ROOT/lefthook.yml" ] && ! grep -q 'rust-guardrails/check.sh' "$ROOT/lefthook.yml"; then
  act lefthook.yml kept "exists without rust-guardrails jobs; add them from templates/lefthook.yml"
else
  owned "$T/lefthook.yml" "$ROOT/lefthook.yml"
fi
if git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
  if command -v lefthook >/dev/null 2>&1 && (cd "$ROOT" && lefthook install >/dev/null 2>&1); then
    act .git/hooks installed "lefthook pre-commit + pre-push"
  else
    act .git/hooks skipped "lefthook install failed or lefthook missing"
  fi
else
  act .git/hooks skipped "not a git repository; run lefthook install after git init"
fi

# AGENTS.md: insert or refresh the marked block, keep everything else.
AG="$ROOT/AGENTS.md"
if [ ! -f "$AG" ]; then
  cp "$T/agents-block.md" "$AG"; act AGENTS.md created ""
elif grep -q '<!-- rust-guardrails:start -->' "$AG"; then
  tmp="$(mktemp)"
  awk -v blk="$T/agents-block.md" '
    /<!-- rust-guardrails:start -->/ { while ((getline l < blk) > 0) print l; skip = 1; next }
    /<!-- rust-guardrails:end -->/ { skip = 0; next }
    !skip { print }' "$AG" >"$tmp"
  if cmp -s "$tmp" "$AG"; then act AGENTS.md unchanged "block current"; rm -f "$tmp"
  else mv "$tmp" "$AG"; act AGENTS.md updated "refreshed rust-guardrails block"; fi
else
  { printf '\n'; cat "$T/agents-block.md"; } >>"$AG"; act AGENTS.md updated "appended rust-guardrails block"
fi

if [ "$CI" = 1 ]; then owned "$T/ci.yml" "$ROOT/.github/workflows/rust-guardrails.yml"; fi
for wf in "$ROOT"/.github/workflows/*.yml "$ROOT"/.github/workflows/*.yaml; do
  [ -f "$wf" ] || continue
  grep -q 'rust-guardrails/check.sh' "$wf" && continue
  act "$(rel "$wf")" note "CI does not call .rust-guardrails/check.sh; local and CI checks can diverge"
done

# ---------- config + mode ----------
CFG="$GR/config.toml"
generated_globs() {
  # Loco: SeaORM entities under src/models/_entities are generated.
  has_dep loco-rs || return 0
  while IFS= read -r m; do
    d="$(dirname "$m")"
    [ -d "$d/src/models/_entities" ] || continue
    r="${d#"$ROOT"}"; r="${r#/}"
    printf '"%ssrc/models/_entities/**"\n' "${r:+$r/}"
  done <<EOF
$MEMBERS
EOF
}
set_cfg() { # key value(raw TOML)
  local tmp; tmp="$(mktemp)"
  awk -v k="$1" -v v="$2" '$0 ~ "^" k "[ \t]*=" { print k " = " v; next } { print }' "$CFG" >"$tmp" && mv "$tmp" "$CFG"
}
cfg_mode() { awk -F'"' '/^mode[ \t]*=/ { print $2; exit }' "$CFG"; }

NEW_CFG=0
if [ ! -f "$CFG" ]; then
  gen="$(generated_globs | paste -sd, - | sed 's/,/, /g')"
  sed -e "s|__MODE__|enforce|" -e "s|__GENERATED__|$gen|" "$T/config.toml" >"$CFG"
  act .rust-guardrails/config.toml created "generated = [${gen}]"
  NEW_CFG=1
fi

FINDINGS="$(printf '%s' "$META" | jq -r .target_directory)/rust-guardrails/findings.json"
count_findings() {
  [ -f "$FINDINGS" ] || die "check.sh produced no report at $FINDINGS" "run .rust-guardrails/check.sh fast to see why"
  jq 'length' "$FINDINGS"
}

REASON=""
if [ "$RATCHET" = 1 ]; then
  [ "$(cfg_mode)" = audit ] || die "--ratchet only applies in audit mode (mode is $(cfg_mode))"
  progress "ratchet: measuring current findings"
  rm -f "$FINDINGS"
  "$GR/check.sh" fast >/dev/null 2>&1
  [ -f "$FINDINGS" ] || die "check.sh produced no report" "run .rust-guardrails/check.sh fast to see why"
  if jq -e 'map(select(.lint | test("^(compile_error|cargo|E[0-9]{4})$"))) | length > 0' "$FINDINGS" >/dev/null; then
    die "the project does not compile, so no lint can be measured" "fix compile errors (check.sh fast), then rerun --ratchet"
  fi
  zero="$(awk '/^\[/ {next} /^[ \t]*[a-z0-9_]+[ \t]*=/ { n=$0; sub(/[ \t]*=.*/, "", n); gsub(/[ \t]/, "", n); print n }' "$T/lints.toml" |
    jq -R . | jq -sc --slurpfile f "$FINDINGS" '($f[0] | map(.lint) | unique) as $hit
      | (. + ["rustfmt"]) | map(select(. as $l | $hit | index($l) | not)) | unique')"
  set_cfg enforced "$(printf '%s' "$zero" | jq -r 'map("\"" + . + "\"") | "[" + join(", ") + "]"')"
  if [ "$(count_findings)" = 0 ]; then set_cfg mode '"enforce"'; REASON="ratchet: zero findings left, switched to enforce"
  else REASON="ratchet: $(printf '%s' "$zero" | jq length) lints enforced, $(count_findings) findings left"; fi
  act .rust-guardrails/config.toml updated "$REASON"
elif [ "$MODE_ARG" != auto ]; then
  set_cfg mode "\"$MODE_ARG\""; REASON="set by --mode $MODE_ARG"
elif [ "$NEW_CFG" = 1 ]; then
  progress "measuring findings to choose the mode"
  rm -f "$FINDINGS"
  "$GR/check.sh" fast >/dev/null 2>&1
  n="$(count_findings)"
  if [ "$n" = 0 ]; then REASON="zero findings: greenfield or already clean"
  else set_cfg mode '"audit"'; REASON="$n findings: brownfield, audit first then ratchet"; fi
else
  REASON="kept existing mode (use --mode to change)"
fi

# ---------- report (TOON) ----------
rows="$(printf '%s' "$ACTIONS" | grep -c .)"
echo "setup: done"
echo "root: $(printf '%s' "$ROOT" | sed "s|^$HOME|~|")"
echo "mode: $(cfg_mode)"
echo "mode_reason: $REASON"
echo "actions[$rows]{file,action,note}:"
printf '%s' "$ACTIONS" | while IFS=, read -r f a n; do
  case "$n" in *[:,\"\[\]\{\}]* | -* | "") n="\"$(printf '%s' "$n" | sed 's/\\/\\\\/g; s/"/\\"/g')\"" ;; esac
  echo "  $f,$a,$n"
done
echo "help:"
echo "  Run \`.rust-guardrails/check.sh\` for the full gate (fmt, clippy, drift, tests, deny, machete)"
if [ "$(cfg_mode)" = audit ]; then
  echo "  Run \`.rust-guardrails/check.sh findings --lint <lint>\` to fix one lint at a time, then \`setup.sh --ratchet\`"
fi
