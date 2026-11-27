#!/usr/bin/env bash
# rust-guardrails setup: make the Rust project in the current directory agent-ready.
# Idempotent: reruns refresh managed files and never overwrite project-owned ones.
#
# Usage: setup.sh [--mode auto|audit|enforce] [--ci] [--no-install]
#   --mode MODE   auto (default): measure the full gate; enforce if zero findings, else audit
#   --ci          also write .github/workflows/rust-guardrails.yml
#   --no-install  skip installing tools (they must already be on PATH)
#   --ratchet     same as .rust-guardrails/check.sh ratchet
#   -h, --help    this help
# Exit: 0 = done, 1 = error, 2 = usage error.

# shellcheck disable=SC2016 # jq programs: $vars are jq, not shell
set -uo pipefail

SKILL_DIR="$(cd "$(dirname "$0")/.." && pwd)"
T="$SKILL_DIR/templates"
GUARDRAILS_HOME="${RUST_GUARDRAILS_HOME:-$HOME/.local/share/rust-guardrails}"
PATH="$GUARDRAILS_HOME/bin:$PATH"
export PATH

usage() { sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; }

MODE_ARG=auto MODE_SET=0 RATCHET=0 CI=0 INSTALL=1
while [ $# -gt 0 ]; do
  case "$1" in
    --mode)
      [ $# -ge 2 ] || { echo "error: --mode needs auto, audit or enforce"; exit 2; }
      case "$2" in auto | audit | enforce) MODE_ARG="$2"; MODE_SET=1 ;; *) echo "error: --mode must be auto, audit or enforce (got $2)"; exit 2 ;; esac
      shift ;;
    --ratchet) RATCHET=1 ;;
    --ci) CI=1 ;;
    --no-install) INSTALL=0 ;;
    -h | --help) usage; exit 0 ;;
    *)
      echo "error: unknown flag $1"
      echo "help: setup.sh [--mode auto|audit|enforce] [--ci] [--no-install] [--ratchet]"
      exit 2 ;;
  esac
  shift
done
if [ "$RATCHET" = 1 ] && [ "$MODE_SET" = 1 ]; then
  echo "error: --ratchet and --mode cannot be combined"
  echo "help: ratchet decides the mode itself; run them separately"
  exit 2
fi

die() { echo "error: $1"; [ -n "${2:-}" ] && echo "help: $2"; exit 1; }
progress() { echo "rust-guardrails: $*" >&2; }

command -v cargo >/dev/null 2>&1 || die "cargo not found" "install Rust from https://rustup.rs"
ROOT_MANIFEST="$(cargo locate-project --workspace --message-format plain 2>/dev/null)" ||
  die "no Cargo project here" "run setup.sh from inside a Rust project"
ROOT="$(dirname "$ROOT_MANIFEST")"
GR="$ROOT/.rust-guardrails"

if [ "$RATCHET" = 1 ]; then
  [ -x "$GR/check.sh" ] || die "rust-guardrails is not set up here" "run setup.sh first"
  exec "$GR/check.sh" ratchet
fi

if [ "$INSTALL" = 1 ]; then
  progress "installing tools"
  "$SKILL_DIR/scripts/install-tools.sh" >&2 || die "tool installation failed" "see the output above"
fi
command -v jq >/dev/null 2>&1 || die "jq not found" "rerun without --no-install"

ACTIONS="$(mktemp)"
trap 'rm -f "$ACTIONS"' EXIT
act() { jq -cn --arg f "$1" --arg a "$2" --arg n "${3:-}" '{file: $f, action: $a, note: $n}' >>"$ACTIONS"; }
rel() { case "$1" in "$ROOT"/*) printf '%s' "${1#"$ROOT"/}" ;; *) printf '%s' "$1" ;; esac; }
# Overwrite through the existing path: keeps symlinks and file modes.
write_back() { cat "$1" >"$2" && rm -f "$1"; }

# Managed file: owned by rust-guardrails, refreshed on every run.
managed() {
  local src="$1" dst="$2"
  mkdir -p "$(dirname "$dst")"
  if [ -f "$dst" ] && cmp -s "$src" "$dst"; then act "$(rel "$dst")" unchanged managed
  elif [ -f "$dst" ]; then cat "$src" >"$dst"; act "$(rel "$dst")" updated managed
  else cp "$src" "$dst"; act "$(rel "$dst")" created managed; fi
}
# Project-owned file: written only when absent.
owned() {
  local src="$1" dst="$2"
  if [ -e "$dst" ]; then act "$(rel "$dst")" kept "exists; left untouched"
  else mkdir -p "$(dirname "$dst")"; cp "$src" "$dst"; act "$(rel "$dst")" created; fi
}

META="$(cd "$ROOT" && cargo metadata --no-deps --format-version 1 2>/dev/null)" || die "cargo metadata failed" "run cargo metadata to see why"
MEMBERS="$(printf '%s' "$META" | jq -r '.packages[].manifest_path')"
MEMBER_COUNT="$(printf '%s\n' "$MEMBERS" | grep -c .)"
has_dep() { printf '%s' "$META" | jq -e --arg d "$1" '[.packages[].dependencies[].name] | index($d) != null' >/dev/null; }
ROOT_IS_PACKAGE=0
grep -q '^[[:space:]]*\[package\]' "$ROOT_MANIFEST" && ROOT_IS_PACKAGE=1
manifests_valid() { (cd "$ROOT" && cargo metadata --no-deps --format-version 1 >/dev/null 2>&1); }

# ---------- managed files in .rust-guardrails/ ----------
for f in check.sh install-tools.sh toon.jq; do managed "$SKILL_DIR/scripts/$f" "$GR/$f"; done
managed "$T/lints.toml" "$GR/lints.toml"
managed "$T/sgconfig.yml" "$GR/sgconfig.yml"
managed "$T/rules-README.md" "$GR/rules/README.md"
for r in "$T"/builtin-rules/*.yml; do managed "$r" "$GR/builtin-rules/$(basename "$r")"; done
chmod +x "$GR/check.sh" "$GR/install-tools.sh"

# ---------- lints ----------
# Additive merge: adds missing shipped lints to [<prefix>.rust]/[<prefix>.clippy],
# never changes an existing entry (drift reports lowered ones). Rolled back if
# cargo can no longer read the manifests.
merge_lints() { # manifest prefix
  local manifest="$1" prefix="$2" backup tmp
  backup="$(mktemp)"; tmp="$(mktemp)"
  cp "$manifest" "$backup"
  awk -v p="$prefix" -v tpl="$T/lints.toml" '
    BEGIN {
      while ((getline l < tpl) > 0) {
        if (l ~ /^#/ || l ~ /^[ \t]*$/) continue
        if (l ~ /^\[rust\]/) { sec = "rust"; continue }
        if (l ~ /^\[clippy\]/) { sec = "clippy"; continue }
        if (sec == "" || l ~ /^[ \t]*#/) continue
        k = l; sub(/[ \t]*=.*/, "", k); gsub(/[ \t]/, "", k)
        order[sec, ++n[sec]] = k; line[sec, k] = l
      }
    }
    { lines[++total] = $0 }
    END {
      cur = ""
      for (i = 1; i <= total; i++) {
        l = lines[i]
        if (l ~ /^[ \t]*\[/) {
          cur = ""
          if (l ~ "^[ \t]*\\[" p "\\.rust\\][ \t]*$") { cur = "rust"; hdr["rust"] = i }
          else if (l ~ "^[ \t]*\\[" p "\\.clippy\\][ \t]*$") { cur = "clippy"; hdr["clippy"] = i }
          continue
        }
        if (cur != "" && l ~ /^[ \t]*[a-z0-9_]+[ \t]*=/) { k = l; sub(/[ \t]*=.*/, "", k); gsub(/[ \t]/, "", k); have[cur, k] = 1 }
      }
      for (i = 1; i <= total; i++) {
        print lines[i]
        for (s in hdr) if (hdr[s] == i) for (j = 1; j <= n[s]; j++) { k = order[s, j]; if (!have[s, k]) print line[s, k] }
      }
      started = 0
      split("rust clippy", secs, " ")
      for (si = 1; si <= 2; si++) {
        s = secs[si]
        if (s in hdr) continue
        if (!started) { print ""; print "# rust-guardrails lints (reasons and sources: .rust-guardrails/lints.toml)"; started = 1 }
        print "[" p "." s "]"
        for (j = 1; j <= n[s]; j++) print line[s, order[s, j]]
      }
    }' "$manifest" >"$tmp"
  if cmp -s "$tmp" "$manifest"; then rm -f "$tmp" "$backup"; act "$(rel "$manifest")" unchanged "[$prefix] complete"; return; fi
  cat "$tmp" >"$manifest"; rm -f "$tmp"
  if manifests_valid; then act "$(rel "$manifest")" updated "added missing lints to [$prefix]"; rm -f "$backup"
  else write_back "$backup" "$manifest"; act "$(rel "$manifest")" kept "could not merge into [$prefix] safely; merge .rust-guardrails/lints-$prefix.toml by hand"; fi
}
# Dotted or inline lints forms are left alone: no safe text merge for them.
uses_other_lints_form() { grep -Eq '^[[:space:]]*lints[[:space:]]*(\.|=)|^[[:space:]]*workspace\.lints' "$1"; }
inherits_workspace() {
  grep -Eq '^[[:space:]]*lints[[:space:]]*=[[:space:]]*\{[^}]*workspace[[:space:]]*=[[:space:]]*true|^[[:space:]]*lints\.workspace[[:space:]]*=[[:space:]]*true' "$1" ||
    awk '/^[ \t]*\[lints\][ \t]*$/ {s=1; next} /^[ \t]*\[/ {s=0} s && /^[ \t]*workspace[ \t]*=[ \t]*true/ {f=1} END {exit !f}' "$1"
}
for p in lints workspace.lints; do
  { printf '# Paste into Cargo.toml if setup could not merge automatically.\n'
    sed -e '/^#/d' -e "s/^\[rust\]/[$p.rust]/" -e "s/^\[clippy\]/[$p.clippy]/" "$T/lints.toml"; } >"$GR/.lints-$p.tmp"
  managed "$GR/.lints-$p.tmp" "$GR/lints-$p.toml"; rm -f "$GR/.lints-$p.tmp"
done

if [ "$MEMBER_COUNT" -gt 1 ] || [ "$ROOT_IS_PACKAGE" = 0 ] || inherits_workspace "$ROOT_MANIFEST" ||
  grep -q '^[[:space:]]*\[workspace\.lints' "$ROOT_MANIFEST"; then
  if uses_other_lints_form "$ROOT_MANIFEST" && ! grep -q '^[[:space:]]*\[workspace\.lints' "$ROOT_MANIFEST"; then
    act Cargo.toml kept "workspace lints use a dotted or inline form; merge .rust-guardrails/lints-workspace.lints.toml by hand"
  else
    merge_lints "$ROOT_MANIFEST" workspace.lints
  fi
  while IFS= read -r m; do
    if inherits_workspace "$m"; then act "$(rel "$m")" unchanged "inherits [workspace.lints]"
    elif grep -Eq '^[[:space:]]*\[lints|^[[:space:]]*lints[[:space:]]*(\.|=)' "$m"; then act "$(rel "$m")" kept "has its own [lints]; drift checks it"
    else
      bak="$(mktemp)"; cp "$m" "$bak"
      printf '\n[lints]\nworkspace = true\n' >>"$m"
      if manifests_valid; then act "$(rel "$m")" updated "[lints] workspace = true"; rm -f "$bak"
      else write_back "$bak" "$m"; act "$(rel "$m")" kept "could not add [lints] workspace = true safely"; fi
    fi
  done <<EOF
$MEMBERS
EOF
else
  if uses_other_lints_form "$ROOT_MANIFEST"; then
    act Cargo.toml kept "lints use a dotted or inline form; merge .rust-guardrails/lints-lints.toml by hand"
  else
    merge_lints "$ROOT_MANIFEST" lints
  fi
fi

# ---------- clippy.toml ----------
if [ -f "$ROOT/clippy.toml" ] || [ -f "$ROOT/.clippy.toml" ]; then
  act clippy.toml kept "exists; compare with the rust-guardrails templates/clippy.toml"
else
  cp "$T/clippy.toml" "$ROOT/clippy.toml"
  if has_dep tokio; then
    printf '\n# Blocking calls stall the async runtime.\ndisallowed-methods = [\n  { path = "std::thread::sleep", reason = "blocks the tokio runtime; use tokio::time::sleep" },\n]\n' >>"$ROOT/clippy.toml"
  fi
  act clippy.toml created
fi

owned "$T/deny.toml" "$ROOT/deny.toml"

# ---------- git hooks (lefthook) and CI ----------
GIT_TOP="$(git -C "$ROOT" rev-parse --show-toplevel 2>/dev/null || true)"
if [ -z "$GIT_TOP" ]; then
  act lefthook.yml skipped "not a git repository; rerun setup after git init"
  [ "$CI" = 1 ] && act .github/workflows skipped "not a git repository; --ci wrote nothing"
elif [ "$(cd "$GIT_TOP" && pwd -P)" != "$(cd "$ROOT" && pwd -P)" ]; then
  act lefthook.yml skipped "Cargo root is inside a larger git repo; add the jobs from templates/lefthook.yml to that repo's hook config with root set"
  [ "$CI" = 1 ] && act .github/workflows skipped "Cargo root is inside a larger git repo; add the steps from templates/ci.yml to that repo's workflow with working-directory set"
else
  existing=""
  for c in lefthook.yml lefthook.yaml lefthook.toml lefthook.json .lefthook.yml .lefthook.yaml .lefthook.toml .lefthook.json \
    .config/lefthook.yml .config/lefthook.yaml .config/lefthook.toml .config/lefthook.json; do
    [ -e "$ROOT/$c" ] && { existing="$c"; break; }
  done
  if [ -n "$existing" ] && ! grep -q 'rust-guardrails/check.sh' "$ROOT/$existing"; then
    act "$existing" kept "has no rust-guardrails jobs; add them from templates/lefthook.yml"
  elif [ -n "$existing" ]; then
    act "$existing" unchanged "has rust-guardrails jobs"
  else
    owned "$T/lefthook.yml" "$ROOT/lefthook.yml"
  fi
  hooks_dir="$(cd "$ROOT" && git rev-parse --git-path hooks)"
  case "$hooks_dir" in /*) ;; *) hooks_dir="$ROOT/$hooks_dir" ;; esac
  foreign=""
  for h in pre-commit pre-push; do
    if [ -f "$hooks_dir/$h" ] && ! grep -q lefthook "$hooks_dir/$h"; then foreign="$foreign $h"; fi
  done
  if [ -n "$(git -C "$ROOT" config --get core.hooksPath 2>/dev/null)" ]; then
    act .git/hooks skipped "core.hooksPath is set; add the rust-guardrails jobs to that hook manager"
  elif [ -n "$foreign" ]; then
    act .git/hooks skipped "existing hand-written hooks:$foreign; move them into lefthook, then run lefthook install"
  elif ! command -v lefthook >/dev/null 2>&1; then
    act .git/hooks skipped "lefthook not installed; run .rust-guardrails/install-tools.sh"
  elif (cd "$ROOT" && lefthook install >/dev/null 2>&1); then
    act .git/hooks installed "lefthook pre-commit and pre-push"
  else
    act .git/hooks skipped "lefthook install failed; run it to see why"
  fi
  [ "$CI" = 1 ] && owned "$T/ci.yml" "$ROOT/.github/workflows/rust-guardrails.yml"
  for wf in "$ROOT"/.github/workflows/*.yml "$ROOT"/.github/workflows/*.yaml; do
    [ -f "$wf" ] || continue
    grep -q 'rust-guardrails/check.sh' "$wf" && continue
    act "$(rel "$wf")" note "does not call .rust-guardrails/check.sh, so CI and local results can differ"
  done
fi

# ---------- AGENTS.md: refresh only a well-formed marked block ----------
AG="$ROOT/AGENTS.md"
if [ ! -e "$AG" ]; then
  cp "$T/agents-block.md" "$AG"; act AGENTS.md created
else
  starts="$(grep -c '<!-- rust-guardrails:start -->' "$AG")"
  ends="$(grep -c '<!-- rust-guardrails:end -->' "$AG")"
  if [ "$starts" = 0 ] && [ "$ends" = 0 ]; then
    { printf '\n'; cat "$T/agents-block.md"; } >>"$AG"; act AGENTS.md updated "appended rust-guardrails block"
  elif [ "$starts" = 1 ] && [ "$ends" = 1 ] &&
    [ "$(grep -n '<!-- rust-guardrails:start -->' "$AG" | cut -d: -f1)" -lt "$(grep -n '<!-- rust-guardrails:end -->' "$AG" | cut -d: -f1)" ]; then
    tmp="$(mktemp)"
    awk -v blk="$T/agents-block.md" '
      /<!-- rust-guardrails:start -->/ { while ((getline l < blk) > 0) print l; skip = 1; next }
      /<!-- rust-guardrails:end -->/ { skip = 0; next }
      !skip { print }' "$AG" >"$tmp"
    if cmp -s "$tmp" "$AG"; then rm -f "$tmp"; act AGENTS.md unchanged "block current"
    else write_back "$tmp" "$AG"; act AGENTS.md updated "refreshed rust-guardrails block"; fi
  else
    act AGENTS.md kept "rust-guardrails markers are damaged (need one start before one end); fix them by hand"
  fi
fi

# ---------- config + mode ----------
CFG="$GR/config.toml"
toml_str() { printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"; }
generated_globs() { # Loco: SeaORM entities under src/models/_entities are generated.
  has_dep loco-rs || return 0
  while IFS= read -r m; do
    d="$(dirname "$m")"
    [ -d "$d/src/models/_entities" ] || continue
    r="${d#"$ROOT"}"; r="${r#/}"
    toml_str "${r:+$r/}src/models/_entities/**"; echo
  done <<EOF
$MEMBERS
EOF
}
cfg_mode() { awk -F'"' '/^mode[ \t]*=/ { print $2; exit }' "$CFG"; }
cfg_set() {
  local tmp; tmp="$(mktemp)"
  awk -v k="$1" -v v="$2" '$0 ~ "^" k "[ \t]*=" { print k " = " v; next } { print }' "$CFG" >"$tmp" && write_back "$tmp" "$CFG"
}

NEW_CFG=0
if [ ! -f "$CFG" ]; then
  gen="$(generated_globs | paste -sd, - | sed 's/,/, /g')"
  # Start in audit: an interrupted setup must not leave a brownfield project in enforce.
  G="$gen" awk '/__GENERATED__/ { print "generated = [" ENVIRON["G"] "]"; next } { gsub(/__MODE__/, "audit"); print }' "$T/config.toml" >"$CFG"
  act .rust-guardrails/config.toml created "generated = [$gen]"
  NEW_CFG=1
fi

FINDINGS="$(printf '%s' "$META" | jq -r .target_directory)/rust-guardrails/findings.json"
REASON=""
if [ "$MODE_ARG" != auto ]; then
  cfg_set mode "\"$MODE_ARG\""; REASON="set by --mode $MODE_ARG"
elif [ "$NEW_CFG" = 1 ]; then
  progress "measuring the full gate to choose the mode (fmt, clippy, drift, tests, deny, machete)"
  rm -f "$FINDINGS"
  "$GR/check.sh" all >/dev/null 2>&1
  [ -f "$FINDINGS" ] || die "check.sh produced no report" "run .rust-guardrails/check.sh to see why"
  n="$(jq 'map(select(.kind != "advisory")) | length' "$FINDINGS")"
  skipped="$(jq -r '[.[] | select(.status == "skipped" and (.note | startswith("no rules") | not)) | .step] | join(" ")' "$(dirname "$FINDINGS")/steps.json")"
  if [ -n "$skipped" ]; then REASON="steps not measured ($skipped): staying in audit; install the tools and run check.sh ratchet"
  elif [ "$n" = 0 ]; then cfg_set mode '"enforce"'; REASON="zero findings in the full gate"
  else REASON="$n findings in the full gate: audit first, then ratchet"; fi
else
  REASON="kept existing mode (use --mode to change)"
fi

# ---------- report (TOON) ----------
jq -L "$GR" -rs --arg root "$(case "$ROOT" in "$HOME"/*) printf '~%s' "${ROOT#"$HOME"}" ;; *) printf '%s' "$ROOT" ;; esac)" \
  --arg mode "$(cfg_mode)" --arg reason "$REASON" '
  include "toon";
  kv("setup"; "done"), kv("root"; $root), kv("mode"; $mode), kv("mode_reason"; $reason),
  table("actions"; ["file", "action", "note"]),
  ([ "Run `.rust-guardrails/check.sh` for the full gate (fmt, clippy, drift, tests, deny, machete)",
     (if $mode == "audit" then "Fix one slice at a time (`check.sh findings --lint <lint>`), then run `.rust-guardrails/check.sh ratchet`" else empty end),
     (if any(.[]; .action == "kept") then "Rows with action kept need a manual merge; the note says what" else empty end)
   ] | map({hint: .}) | table("help"; ["hint"]))
' "$ACTIONS"
