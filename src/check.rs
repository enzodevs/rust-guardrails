//! `check`: the single quality gate. TOON on stdout, progress on stderr, logs and
//! the last report in `<target>/rust-guardrails/`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde_json::{Value as Json, json};
use toml_edit::DocumentMut;

use crate::config::{Config, Mode};
use crate::lints;
use crate::scan;
use crate::toon::{Cell, Doc};
use crate::util::{
    Fail, Res, TempDir, best_effort, cmd, output, progress, run_logged, tail_note, tilde, tool_path, truncate, which,
};

pub const USAGE: &str = "\
rust-guardrails check: the single quality gate for this Rust project.
Output is TOON on stdout; progress goes to stderr; logs in <target>/rust-guardrails/.

Usage: check.sh [all|fast|findings|ratchet|mutants] [flags]
  all (default)  fmt, clippy, drift, tests, cargo-deny, cargo-machete, ast-grep
  fast           fmt, clippy, drift (pre-commit)
  findings       show the last report again, without rebuilding
  ratchet        audit mode: run all, then enforce every check that reached zero
  mutants        mutation-test the Rust lines changed vs --base (default HEAD,
                 plus untracked files); advisory, never blocks; minutes, not seconds
Flags (all, fast, findings):
  --lint NAME    show only this lint/rule     --path PREFIX  only files under PREFIX
  --limit N      rows to show (default 20, 0 = all)
  --require-mode MODE  fail unless config.toml mode is MODE (use enforce in CI)
  --base REF     mutants only: compare against REF (for a branch: --base main)
  -h, --help     this help                    -V, --version  print version
Exit: 0 = no blocking findings, 1 = blocking findings or setup error, 2 = usage error.
Filters change what is shown, never the verdict or the exit code.
";

const BUILTIN_RULES: [(&str, &str); 2] = [
    ("axum-path-syntax.yml", include_str!("../templates/builtin-rules/axum-path-syntax.yml")),
    ("sqlx-sqlite-fetch-returning.yml", include_str!("../templates/builtin-rules/sqlx-sqlite-fetch-returning.yml")),
];

pub fn builtin_rules() -> &'static [(&'static str, &'static str)] {
    &BUILTIN_RULES
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Blocks in enforce mode, or when its lint is ratcheted.
    Normal,
    /// Always blocks.
    Hard,
    /// Never blocks.
    Advisory,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Hard => "hard",
            Self::Advisory => "advisory",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "hard" => Self::Hard,
            "advisory" => Self::Advisory,
            _ => Self::Normal,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub step: String,
    pub lint: String,
    pub file: String,
    pub line: u64,
    pub message: String,
    pub kind: Kind,
    pub blocking: bool,
}

impl Finding {
    fn key(&self) -> (String, String, String, u64, String) {
        (self.step.clone(), self.lint.clone(), self.file.clone(), self.line, self.message.clone())
    }

    fn to_json(&self) -> Json {
        json!({"step": self.step, "lint": self.lint, "file": self.file, "line": self.line,
               "message": self.message, "kind": self.kind.as_str(), "blocking": self.blocking})
    }

    fn from_json(v: &Json) -> Self {
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or_default().to_owned();
        Self {
            step: s("step"),
            lint: s("lint"),
            file: s("file"),
            line: v.get("line").and_then(Json::as_u64).unwrap_or(0),
            message: s("message"),
            kind: Kind::parse(&s("kind")),
            blocking: v.get("blocking").and_then(Json::as_bool).unwrap_or(false),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Step {
    pub step: String,
    pub status: String,
    pub note: String,
}

impl Step {
    fn to_json(&self) -> Json {
        json!({"step": self.step, "status": self.status, "note": self.note})
    }

    fn from_json(v: &Json) -> Self {
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or_default().to_owned();
        Self { step: s("step"), status: s("status"), note: s("note") }
    }

    /// Skipped for a missing tool or input; "no rules" is a measured zero.
    pub fn unmeasured(&self) -> bool {
        self.status == "skipped" && !self.note.starts_with("no rules")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    All,
    Fast,
    Findings,
    Ratchet,
    Mutants,
}

impl Command {
    const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Fast => "fast",
            Self::Findings => "findings",
            Self::Ratchet => "ratchet",
            Self::Mutants => "mutants",
        }
    }
}

#[derive(Default)]
struct Filter {
    lint: String,
    path: String,
    limit: usize,
}

struct Args {
    command: Command,
    filter: Filter,
    require_mode: Option<Mode>,
    base: Option<String>,
}

enum Parsed {
    Run(Args),
    Help,
    Version,
}

fn value_of<'a>(it: &mut impl Iterator<Item = &'a String>, flag: &str, what: &str) -> Res<&'a String> {
    it.next().ok_or_else(|| Fail::usage(format!("{flag} needs {what}"), ""))
}

fn parse_args(args: &[String]) -> Res<Parsed> {
    let mut a = Args {
        command: Command::All,
        filter: Filter { limit: 20, ..Filter::default() },
        require_mode: None,
        base: None,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "all" => a.command = Command::All,
            "fast" => a.command = Command::Fast,
            "findings" => a.command = Command::Findings,
            "ratchet" => a.command = Command::Ratchet,
            "mutants" => a.command = Command::Mutants,
            "--base" => a.base = Some(value_of(&mut it, "--base", "a git ref")?.clone()),
            "--lint" => {
                let v = value_of(&mut it, "--lint", "a value")?;
                a.filter.lint = v.strip_prefix("clippy::").unwrap_or(v).to_owned();
            }
            "--path" => {
                let v = value_of(&mut it, "--path", "a value")?;
                a.filter.path = v.strip_prefix("./").unwrap_or(v).to_owned();
            }
            "--limit" => {
                let v = value_of(&mut it, "--limit", "a value")?;
                a.filter.limit = v.parse().map_err(|e| Fail::usage(format!("--limit must be a number ({e})"), ""))?;
            }
            "--require-mode" => {
                let v = value_of(&mut it, "--require-mode", "audit or enforce")?;
                a.require_mode =
                    Some(Mode::parse(v).ok_or_else(|| Fail::usage("--require-mode must be audit or enforce", ""))?);
            }
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "-v" | "--version" => return Ok(Parsed::Version),
            other => {
                return Err(Fail::usage(
                    format!("unknown argument {other}"),
                    "check.sh [all|fast|findings|ratchet|mutants] [--lint NAME] [--path PREFIX] [--limit N] [--require-mode MODE] [--base REF]",
                ));
            }
        }
    }
    if a.command == Command::Ratchet && (!a.filter.lint.is_empty() || !a.filter.path.is_empty()) {
        return Err(Fail::usage("ratchet takes no filters", ""));
    }
    if a.base.is_some() && a.command != Command::Mutants {
        return Err(Fail::usage("--base only applies to mutants", ""));
    }
    Ok(Parsed::Run(a))
}

pub fn main(args: &[String]) -> u8 {
    match parse_args(args) {
        Ok(Parsed::Help) => {
            print!("{USAGE}");
            0
        }
        Ok(Parsed::Version) => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            0
        }
        Ok(Parsed::Run(a)) => match run(&a) {
            Ok(code) => code,
            Err(f) => f.print(),
        },
        Err(f) => f.print(),
    }
}

struct Ctx {
    root: PathBuf,
    gr: PathBuf,
    cfg: Config,
    meta: Json,
    out_dir: PathBuf,
    logs: PathBuf,
    run: PathBuf,
    path_env: OsString,
    generated: GlobSet,
    findings: Vec<Finding>,
    steps: Vec<Step>,
}

pub fn metadata(path_env: &OsString, root: &Path) -> Res<Json> {
    let text = output(cmd(path_env, root, "cargo").args(["metadata", "--no-deps", "--format-version", "1"]))
        .ok_or_else(|| Fail::new("cargo metadata failed", "run cargo metadata in the project root to see why"))?;
    serde_json::from_str(&text).map_err(|e| Fail::new(format!("cargo metadata printed invalid JSON ({e})"), ""))
}

/// `<target>/rust-guardrails`, plus a per-project subdirectory when the target
/// directory is shared with other projects (outside the workspace root).
pub fn target_dir(meta: &Json) -> PathBuf {
    let target = PathBuf::from(meta.get("target_directory").and_then(Json::as_str).unwrap_or("target"));
    let root = PathBuf::from(meta.get("workspace_root").and_then(Json::as_str).unwrap_or_default());
    let out = target.join("rust-guardrails");
    if target.starts_with(&root) {
        return out;
    }
    // FNV-1a: a stable short name for the root path.
    let hash = root
        .display()
        .to_string()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    out.join(format!("{name}-{:08x}", hash & 0xffff_ffff))
}

fn packages(meta: &Json) -> &[Json] {
    meta.get("packages").and_then(Json::as_array).map_or(&[], Vec::as_slice)
}

fn str_of<'a>(v: &'a Json, k: &str) -> &'a str {
    v.get(k).and_then(Json::as_str).unwrap_or_default()
}

pub fn glob_set(globs: &[String]) -> Res<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for g in globs {
        let glob = GlobBuilder::new(g).literal_separator(true).build().map_err(|e| {
            Fail::new(format!("invalid generated glob {g} ({e})"), "fix generated in .rust-guardrails/config.toml")
        })?;
        b.add(glob);
    }
    b.build().map_err(|e| Fail::new(format!("invalid generated globs ({e})"), ""))
}

fn run(a: &Args) -> Res<u8> {
    let path_env = tool_path();
    if which(&path_env, "cargo").is_none() {
        return Err(Fail::new("cargo not found", "install Rust from https://rustup.rs"));
    }
    // Set by the project's check.sh shim, so a flag cannot point the gate at another project.
    let given = match std::env::var_os("RUST_GUARDRAILS_ROOT").filter(|r| !r.is_empty()) {
        Some(r) => PathBuf::from(r),
        None => std::env::current_dir().map_err(|e| Fail::new(format!("no current directory ({e})"), ""))?,
    };
    let root = fs::canonicalize(&given).unwrap_or(given);
    if !root.join("Cargo.toml").is_file() {
        return Err(Fail::new(
            format!("no Cargo.toml at {}", tilde(&root)),
            "check.sh must live in <project>/.rust-guardrails/",
        ));
    }
    let gr = root.join(".rust-guardrails");
    let cfg = Config::load(&gr.join("config.toml"))?;
    if let Some(want) = a.require_mode
        && want != cfg.mode
    {
        return Err(Fail::new(
            format!("mode is {} but --require-mode {} was given", cfg.mode.as_str(), want.as_str()),
            "the mode in .rust-guardrails/config.toml was changed; restore it or update the CI call",
        ));
    }
    let meta = metadata(&path_env, &root)?;
    let out_dir = target_dir(&meta);
    fs::create_dir_all(out_dir.join("logs"))
        .map_err(|e| Fail::new(format!("cannot create {} ({e})", tilde(&out_dir)), ""))?;
    let generated = glob_set(&cfg.generated)?;

    if a.command == Command::Findings {
        let read =
            |f: &str| fs::read_to_string(out_dir.join(f)).ok().and_then(|t| serde_json::from_str::<Json>(&t).ok());
        let Some(Json::Array(fs_json)) = read("findings.json") else {
            return Err(Fail::new("no report yet", "run .rust-guardrails/check.sh first"));
        };
        let findings: Vec<Finding> = fs_json.iter().map(Finding::from_json).collect();
        let steps: Vec<Step> = match read("steps.json") {
            Some(Json::Array(s)) => s.iter().map(Step::from_json).collect(),
            _ => Vec::new(),
        };
        let source = fs::read_to_string(out_dir.join("source")).unwrap_or_else(|_| "unknown".to_owned());
        print!("{}", report(&findings, &steps, &source, &a.filter, &cfg, &rel_out(&root, &out_dir)));
        return Ok(u8::from(findings.iter().any(|f| f.blocking)));
    }
    if a.command == Command::Ratchet && cfg.mode != Mode::Audit {
        return Err(Fail::new(format!("ratchet only applies in audit mode (mode is {})", cfg.mode.as_str()), ""));
    }

    crate::util::remove_stale(&out_dir, ".run.");
    let run_dir = TempDir::new_in(&out_dir, ".run.")
        .map_err(|e| Fail::new(format!("cannot create a run directory in {} ({e})", tilde(&out_dir)), ""))?;
    let logs = run_dir.0.join("logs");
    fs::create_dir_all(&logs).map_err(|e| Fail::new(format!("cannot create {} ({e})", tilde(&logs)), ""))?;
    let mut ctx = Ctx {
        root,
        gr,
        cfg,
        meta,
        out_dir,
        logs,
        run: run_dir.0.clone(),
        path_env,
        generated,
        findings: Vec::new(),
        steps: Vec::new(),
    };

    if a.command == Command::Mutants {
        ctx.step_mutants(a.base.as_deref().unwrap_or("HEAD"));
        ctx.finalize();
        let all = Filter { limit: 0, ..Filter::default() };
        let rel = rel_out(&ctx.root, &ctx.out_dir);
        let full = report(&ctx.findings, &ctx.steps, "mutants", &all, &ctx.cfg, &rel);
        best_effort(fs::write(ctx.out_dir.join("mutants.toon"), full));
        best_effort(fs::copy(ctx.logs.join("mutants.log"), ctx.out_dir.join("logs/mutants.log")));
        print!("{}", report(&ctx.findings, &ctx.steps, "mutants", &a.filter, &ctx.cfg, &rel));
        return Ok(u8::from(ctx.findings.iter().any(|f| f.blocking)));
    }

    let run_cmd = if a.command == Command::Ratchet { Command::All } else { a.command };
    ctx.step_fmt();
    ctx.step_clippy();
    ctx.step_drift();
    let mut rule_ids = Vec::new();
    if run_cmd == Command::All {
        ctx.step_test();
        ctx.step_deny();
        ctx.step_machete();
        rule_ids = ctx.step_astgrep();
    }
    if ctx.cfg.mode == Mode::Enforce {
        // A skipped step measured nothing; in enforce mode that must not pass.
        let unmeasured: Vec<(String, String)> =
            ctx.steps.iter().filter(|s| s.unmeasured()).map(|s| (s.step.clone(), s.note.clone())).collect();
        for (step, note) in unmeasured {
            ctx.add(&step, "guardrails_setup", "", 0, &format!("{step} did not run: {note}"), Kind::Hard);
        }
    }
    ctx.finalize();
    ctx.publish(run_cmd.as_str())?;
    drop(run_dir);

    if a.command == Command::Ratchet {
        return ctx.ratchet(&rule_ids);
    }
    print!(
        "{}",
        report(&ctx.findings, &ctx.steps, run_cmd.as_str(), &a.filter, &ctx.cfg, &rel_out(&ctx.root, &ctx.out_dir))
    );
    Ok(u8::from(ctx.findings.iter().any(|f| f.blocking)))
}

fn rel_out(root: &Path, out_dir: &Path) -> String {
    out_dir.strip_prefix(root).map_or_else(|_| tilde(out_dir), |p| p.display().to_string())
}

impl Ctx {
    fn add(&mut self, step: &str, lint: &str, file: &str, line: u64, message: &str, kind: Kind) {
        self.findings.push(Finding {
            step: step.to_owned(),
            lint: lint.to_owned(),
            file: file.to_owned(),
            line,
            message: truncate(message, 200),
            kind,
            blocking: false,
        });
    }

    fn step(&mut self, step: &str, status: &str, note: &str) {
        self.steps.push(Step { step: step.to_owned(), status: status.to_owned(), note: note.to_owned() });
    }

    fn has_findings(&self, step: &str) -> bool {
        self.findings.iter().any(|f| f.step == step)
    }

    fn pass_or_fail(&mut self, step: &str, failed: bool, note: &str) {
        let failed = failed || self.has_findings(step);
        self.step(step, if failed { "fail" } else { "pass" }, note);
    }

    fn cargo(&self) -> std::process::Command {
        cmd(&self.path_env, &self.root, "cargo")
    }

    fn has_tool(&self, tool: &str) -> bool {
        which(&self.path_env, tool).is_some()
    }

    /// A path relative to the project root when inside it.
    fn rel(&self, p: &str) -> String {
        let path = Path::new(p);
        if path.is_absolute() {
            // The root is canonical; tools may print a symlinked form (macOS /var -> /private/var).
            let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            return path
                .strip_prefix(&self.root)
                .or_else(|_| canon.strip_prefix(&self.root))
                .map_or_else(|_| tilde(path), |r| r.display().to_string());
        }
        p.strip_prefix("./").unwrap_or(p).to_owned()
    }

    fn is_generated(&self, rel: &str) -> bool {
        self.generated.is_match(rel)
    }

    fn log(&self, name: &str) -> PathBuf {
        self.logs.join(name)
    }

    fn step_fmt(&mut self) {
        progress("fmt");
        let log = self.log("fmt.log");
        let rc = run_logged(self.cargo().args(["fmt", "--all", "--", "--check", "-l"]), &log, None).unwrap_or(-1);
        if rc == 0 {
            self.step("fmt", "pass", "");
            return;
        }
        let text = fs::read_to_string(&log).unwrap_or_default();
        let mut listed = 0;
        for line in text.lines() {
            let f = self.rel(line.trim());
            if f.is_empty() || !self.root.join(&f).is_file() {
                continue;
            }
            listed += 1;
            if !self.is_generated(&f) {
                self.add("fmt", "rustfmt", &f, 0, "not formatted; run cargo fmt --all", Kind::Normal);
            }
        }
        if listed == 0 {
            let note = format!("cargo fmt failed: {}", tail_note(&log, 4));
            self.add("fmt", "rustfmt", "Cargo.toml", 0, &note, Kind::Hard);
        }
        let note = if self.has_findings("fmt") { "" } else { "only generated files unformatted" };
        self.pass_or_fail("fmt", false, note);
    }

    fn step_clippy(&mut self) {
        progress("clippy (cargo clippy --workspace --all-targets)");
        let (json_log, log) = (self.log("clippy.jsonl"), self.log("clippy.log"));
        let rc = run_logged(
            self.cargo().args(["clippy", "--workspace", "--all-targets", "--message-format=json"]),
            &json_log,
            Some(&log),
        )
        .unwrap_or(-1);
        let text = fs::read_to_string(&json_log).unwrap_or_default();
        let mut seen = BTreeSet::new();
        let mut compile_error = false;
        let mut unreadable = 0_usize;
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Json>(line) else {
                unreadable += usize::from(!line.trim().is_empty());
                continue;
            };
            if str_of(&v, "reason") != "compiler-message" {
                continue;
            }
            let Some(m) = v.get("message") else { continue };
            let level = str_of(m, "level");
            if level != "warning" && level != "error" {
                continue;
            }
            let spans = m.get("spans").and_then(Json::as_array).map_or(&[][..], Vec::as_slice);
            let Some(span) = spans.iter().find(|s| s.get("is_primary").and_then(Json::as_bool) == Some(true)) else {
                continue;
            };
            compile_error |= level == "error";
            let code = m.get("code").and_then(|c| c.get("code")).and_then(Json::as_str).unwrap_or_default();
            let code = code.strip_prefix("clippy::").unwrap_or(code);
            let lint = if code.is_empty() { "compile_error" } else { code };
            let file = self.rel(str_of(span, "file_name"));
            let line_no = span.get("line_start").and_then(Json::as_u64).unwrap_or(0);
            let message = str_of(m, "message").lines().next().unwrap_or_default().to_owned();
            // Generated code is exempt from lints, never from compile errors.
            let skip = level != "error" && self.is_generated(&file);
            if skip || !seen.insert((lint.to_owned(), file.clone(), line_no, message.clone())) {
                continue;
            }
            let kind = if level == "error" { Kind::Hard } else { Kind::Normal };
            self.add("clippy", lint, &file, line_no, &message, kind);
        }
        if unreadable > 0 {
            let note = format!("{unreadable} lines of clippy output are not JSON; see {}", tilde(&json_log));
            self.add("clippy", "guardrails_internal", "", 0, &note, Kind::Hard);
        }
        if rc != 0 && !compile_error {
            let note = format!("cargo clippy failed: {}", tail_note(&log, 4));
            self.add("clippy", "cargo", "Cargo.toml", 0, &note, Kind::Hard);
        }
        self.pass_or_fail("clippy", rc != 0, "");
    }

    fn drift(&mut self, file: &str, message: &str, line: u64) {
        self.add("drift", "guardrails_drift", file, line, message, Kind::Hard);
    }

    /// The ways an agent can switch the gate off without touching code under test.
    fn step_drift(&mut self) {
        progress("drift");
        const CFG: &str = ".rust-guardrails/config.toml";

        // Exceptions must carry a reason.
        let mut excepted_lints = BTreeSet::new();
        let mut excepted_files = BTreeSet::new();
        for ex in self.cfg.exceptions.clone() {
            if let Some(rest) = ex.strip_prefix("source:") {
                match rest.split_once(':') {
                    Some((f, r)) if !f.trim().is_empty() && !r.trim().is_empty() => {
                        excepted_files.insert(f.trim().to_owned());
                    }
                    _ => self.drift(CFG, &format!("exception {ex} must be source:<file>: reason"), 0),
                }
            } else if let Some((lint, reason)) = ex.split_once(':') {
                if reason.trim().is_empty() || lint.trim().is_empty() {
                    self.drift(CFG, &format!("exception {ex} has no reason"), 0);
                } else {
                    excepted_lints.insert(lint.trim().to_owned());
                }
            } else {
                self.drift(CFG, &format!("exception {ex} must be lint: reason"), 0);
            }
        }

        // Which manifest holds the lints for each member (its own or the workspace's).
        let root_manifest = self.root.join("Cargo.toml");
        let mut holders: Vec<(PathBuf, &str)> = Vec::new();
        let manifests: Vec<String> =
            packages(&self.meta).iter().map(|p| str_of(p, "manifest_path").to_owned()).collect();
        for m in &manifests {
            let doc = read_doc(Path::new(m));
            let holder = if doc.as_ref().is_some_and(lints::inherits_workspace) {
                (root_manifest.clone(), "workspace.lints")
            } else {
                (PathBuf::from(m), "lints")
            };
            if !holders.contains(&holder) {
                holders.push(holder);
            }
        }
        let required = lints::required();
        for (manifest, prefix) in holders {
            let file = self.rel(&manifest.display().to_string());
            let Some(doc) = read_doc(&manifest) else {
                self.drift(&file, "cannot parse this manifest", 0);
                continue;
            };
            let declared = lints::declared(&doc, prefix);
            for (sec, lint) in &required {
                if excepted_lints.contains(lint) {
                    continue;
                }
                match declared.get(&((*sec).to_owned(), lint.clone())).map(|(l, _)| l.as_str()) {
                    Some("warn" | "deny" | "forbid") => {}
                    None => self.drift(&file, &format!("{lint} missing from [{prefix}.{sec}]"), 0),
                    Some(level) => {
                        self.drift(
                            &file,
                            &format!(
                                "{lint} set to {level} in [{prefix}.{sec}]; keep warn, or add an exception with a reason"
                            ),
                            0,
                        );
                    }
                }
            }
            for group in lints::LINT_GROUPS {
                if declared.iter().any(|((_, n), (l, _))| n == group && l == "allow") {
                    self.drift(
                        &file,
                        &format!("lint group {group} set to allow in [{prefix}] silences the shipped lints"),
                        0,
                    );
                }
            }
            // A positive-priority allow on any lint overrides the warn levels above it.
            for ((_, name), (level, prio)) in &declared {
                if level == "allow" && *prio > 0 {
                    self.drift(
                        &file,
                        &format!("{name} = allow with priority > 0 in [{prefix}] overrides the shipped lints"),
                        0,
                    );
                }
            }
        }

        // rust-version below 1.81 disables #[expect] and the allow_attributes lint.
        for p in packages(&self.meta).to_vec() {
            let rv = str_of(&p, "rust_version");
            if !rv.is_empty() && version_below(rv, 1, 81) {
                let file = self.rel(str_of(&p, "manifest_path"));
                self.add(
                    "drift",
                    "guardrails_msrv",
                    &file,
                    0,
                    &format!("rust-version {rv} < 1.81: #[expect] and allow_attributes do not work"),
                    Kind::Advisory,
                );
            }
        }

        // Source attributes that switch lints off.
        let shipped = lints::required_names();
        for src in self.rust_files() {
            let path = self.root.join(&src);
            if !path.is_file() {
                continue;
            }
            if self.is_generated(&src) {
                let head: String =
                    fs::read_to_string(&path).unwrap_or_default().lines().take(10).collect::<Vec<_>>().join("\n");
                if !head.contains("@generated") {
                    self.drift(
                        CFG,
                        &format!("generated glob matches {src}, which has no @generated header; narrow the glob"),
                        0,
                    );
                }
                continue;
            }
            if excepted_files.contains(&src) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                self.drift(&src, "cannot read this source file, so it was not scanned", 0);
                continue;
            };
            let hint = format!("if it is legitimate, add exception source:{src}: reason");
            match scan::offending_lines(&text, &shipped) {
                Ok(lines) => {
                    for l in lines {
                        let msg = format!(
                            "switches lints off for clippy (lint group, allow_attributes, module-wide allow/expect of a shipped lint, or cfg on clippy); {hint}"
                        );
                        self.drift(&src, &msg, u64::try_from(l).unwrap_or(0));
                    }
                }
                // Non-.rs inputs (include_str! data, templates) are scanned only when they are Rust.
                Err(_) if !src.ends_with(".rs") => {}
                Err(e) => self.drift(&src, &format!("does not tokenize, so it was not scanned ({e}); {hint}"), 0),
            }
            for l in scan::ast_grep_ignores(&text) {
                self.drift(
                    &src,
                    &format!("ast-grep-ignore hides ast-grep findings; {hint}"),
                    u64::try_from(l).unwrap_or(0),
                );
            }
        }

        // Cargo settings that allow or cap lints, or replace the commands the gate runs.
        for (k, v) in std::env::vars_os() {
            let (k, v) = (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned());
            if let Some(issue) = env_issue(&k, &v) {
                self.drift(&format!("env {k}"), &issue, 0);
            }
        }
        for cfgf in cargo_configs(&self.root) {
            let Ok(text) = fs::read_to_string(&cfgf) else {
                continue;
            };
            let file = self.rel(&cfgf.display().to_string());
            for issue in cargo_config_issues(&text) {
                self.drift(&file, &issue, 0);
            }
        }

        // clippy.toml settings that loosen shipped lints, in every file clippy reads.
        for conf in self.clippy_confs() {
            let file = self.rel(&conf.display().to_string());
            let text = fs::read_to_string(&conf).unwrap_or_default();
            match text.parse::<DocumentMut>() {
                Ok(doc) => {
                    for (key, _) in doc.iter() {
                        if LOOSENING_CLIPPY_KEYS.contains(&key) && !excepted_lints.contains(key) {
                            let msg =
                                format!("{key} loosens a shipped lint; remove it, or add exception {key}: reason");
                            self.drift(&file, &msg, 0);
                        }
                    }
                }
                Err(e) => self.drift(&file, &format!("cannot parse ({e}), so the gate cannot check it"), 0),
            }
        }

        // In enforce mode a required input must exist.
        if self.cfg.mode == Mode::Enforce && !self.root.join("deny.toml").is_file() {
            self.drift("deny.toml", "missing: cargo-deny cannot run; restore it (setup.sh writes the template)", 0);
        }
        self.pass_or_fail("drift", false, "");
    }

    /// The clippy.toml each member reads (the first found from its directory up),
    /// plus the one in `CLIPPY_CONF_DIR`.
    fn clippy_confs(&self) -> Vec<PathBuf> {
        let mut out = BTreeSet::new();
        let mut dirs: Vec<PathBuf> = packages(&self.meta)
            .iter()
            .filter_map(|p| Path::new(str_of(p, "manifest_path")).parent().map(Path::to_path_buf))
            .collect();
        dirs.push(self.root.clone());
        for d in dirs {
            let found =
                d.ancestors().flat_map(|a| [a.join("clippy.toml"), a.join(".clippy.toml")]).find(|p| p.is_file());
            out.extend(found);
        }
        if let Some(dir) = std::env::var_os("CLIPPY_CONF_DIR") {
            let dir = PathBuf::from(dir);
            out.extend([dir.join("clippy.toml"), dir.join(".clippy.toml")].into_iter().find(|p| p.is_file()));
        }
        out.into_iter().collect()
    }

    /// Every source file cargo compiled (from dep-info, so `#[path]`, `include!` and
    /// gitignored files count) plus tracked and untracked .rs files.
    fn rust_files(&self) -> Vec<String> {
        let target = PathBuf::from(str_of(&self.meta, "target_directory"));
        let mut files: BTreeSet<String> = source_files(&self.path_env, &self.root, &self.meta).into_iter().collect();
        for dep in dep_info_sources(&target, &self.root) {
            files.insert(dep);
        }
        files.into_iter().collect()
    }

    fn in_git(&self) -> bool {
        crate::util::succeeds(cmd(&self.path_env, &self.root, "git").args(["rev-parse", "--git-dir"]))
    }

    fn step_test(&mut self) {
        let log = self.log("test.log");
        let mut failed = false;
        if self.cfg.nextest {
            if !self.has_tool("cargo-nextest") {
                self.add(
                    "test",
                    "guardrails_setup",
                    ".rust-guardrails/config.toml",
                    0,
                    "test_runner is nextest but cargo-nextest is not installed; run .rust-guardrails/install-tools.sh",
                    Kind::Hard,
                );
                self.step("test", "fail", "");
                return;
            }
            progress("tests (cargo nextest)");
            let args = [
                "nextest",
                "run",
                "--workspace",
                "--no-fail-fast",
                "--no-tests=pass",
                "--hide-progress-bar",
                "--status-level",
                "fail",
                "--final-status-level",
                "fail",
            ];
            failed |= run_logged(self.cargo().args(args), &log, None).unwrap_or(-1) != 0;
            let has_lib = packages(&self.meta).iter().any(|p| {
                p.get("targets").and_then(Json::as_array).is_some_and(|ts| {
                    ts.iter()
                        .any(|t| t.get("kind").and_then(Json::as_array).is_some_and(|k| k.iter().any(|x| x == "lib")))
                })
            });
            if has_lib {
                progress("doctests (cargo test --doc)");
                let doc_log = self.log("doctest.log");
                failed |=
                    run_logged(self.cargo().args(["test", "--workspace", "--doc"]), &doc_log, None).unwrap_or(-1) != 0;
                let doc = fs::read_to_string(&doc_log).unwrap_or_default();
                best_effort(append(&log, &doc));
            }
        } else {
            progress("tests (cargo test)");
            failed |=
                run_logged(self.cargo().args(["test", "--workspace", "--no-fail-fast"]), &log, None).unwrap_or(-1) != 0;
        }
        let text = fs::read_to_string(&log).unwrap_or_default();
        let mut names = BTreeSet::new();
        for line in text.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("FAIL [")
                && line.starts_with(char::is_whitespace)
                && let Some((_, name)) = rest.split_once(']')
            {
                names.insert(name.trim().to_owned());
            }
            if let Some(name) = line.strip_prefix("test ").and_then(|l| l.strip_suffix(" ... FAILED")) {
                names.insert(name.to_owned());
            }
        }
        for n in &names {
            self.add("test", "test_failed", "", 0, n, Kind::Hard);
        }
        if failed && names.is_empty() {
            let note = format!("test run failed: {}", tail_note(&log, 4));
            self.add("test", "test_failed", "", 0, &note, Kind::Hard);
        }
        self.pass_or_fail("test", failed, "");
    }

    fn step_deny(&mut self) {
        if !self.has_tool("cargo-deny") {
            self.step("deny", "skipped", "cargo-deny not installed; run .rust-guardrails/install-tools.sh");
            return;
        }
        if !self.root.join("deny.toml").is_file() {
            self.step("deny", "skipped", "no deny.toml");
            return;
        }
        progress("cargo deny");
        let log = self.log("deny.log");
        let rc =
            run_logged(self.cargo().args(["deny", "--format", "json", "--log-level", "error", "check"]), &log, None)
                .unwrap_or(-1);
        let members: BTreeSet<&str> = packages(&self.meta).iter().map(|p| str_of(p, "name")).collect();
        let text = fs::read_to_string(&log).unwrap_or_default();
        let mut diagnostics = false;
        let mut found = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Json>(line) else {
                continue;
            };
            if str_of(&v, "type") != "diagnostic" {
                continue;
            }
            diagnostics = true;
            let Some(f) = v.get("fields") else { continue };
            if str_of(f, "severity") != "error" {
                continue;
            }
            let krate = f.get("graphs").and_then(|g| g.get(0)).and_then(|g| g.get("Krate"));
            let code = f.get("code").and_then(Json::as_str).unwrap_or("error");
            // Workspace crates are the project itself: an unpublished app needs no license.
            if code == "unlicensed" && krate.is_some_and(|k| members.contains(str_of(k, "name"))) {
                continue;
            }
            let mut msg =
                krate.map_or_else(String::new, |k| format!("{} {}: ", str_of(k, "name"), str_of(k, "version")));
            msg.push_str(str_of(f, "message"));
            let labels: BTreeSet<&str> = f
                .get("labels")
                .and_then(Json::as_array)
                .map(|ls| {
                    ls.iter().filter_map(|l| l.get("span").and_then(Json::as_str)).filter(|s| !s.is_empty()).collect()
                })
                .unwrap_or_default();
            if !labels.is_empty() {
                msg.push_str(&format!(" ({})", labels.into_iter().collect::<Vec<_>>().join(", ")));
            }
            found.push((format!("deny::{code}"), msg));
        }
        for (lint, msg) in found {
            self.add("deny", &lint, "Cargo.lock", 0, &msg, Kind::Normal);
        }
        if !self.has_findings("deny") && rc != 0 && !diagnostics {
            let note = format!("cargo deny failed: {}", tail_note(&log, 4));
            self.add("deny", "deny::error", "deny.toml", 0, &note, Kind::Hard);
        }
        self.pass_or_fail("deny", false, "");
    }

    fn step_machete(&mut self) {
        if !self.has_tool("cargo-machete") {
            self.step("machete", "skipped", "cargo-machete not installed; run .rust-guardrails/install-tools.sh");
            return;
        }
        progress("cargo machete");
        let log = self.log("machete.log");
        // --with-metadata resolves renamed lib names (package foo-rs, lib foo); without it they look unused.
        let rc = run_logged(self.cargo().args(["machete", "--with-metadata"]), &log, None).unwrap_or(-1);
        let text = fs::read_to_string(&log).unwrap_or_default();
        let mut manifest = String::new();
        let mut found = Vec::new();
        for line in text.lines() {
            if let Some((_, m)) = line.split_once(" -- ") {
                manifest = self.rel(m.trim_end_matches(':'));
            } else if let Some(dep) = line.strip_prefix('\t') {
                // machete reads source text, so crates used only by macro expansions look unused.
                found.push((
                    manifest.clone(),
                    format!(
                        "unused dependency {dep}; if cargo check fails without it, a macro uses it: list it in [package.metadata.cargo-machete] ignored"
                    ),
                ));
            }
        }
        for (m, msg) in found {
            self.add("machete", "unused_dependency", &m, 0, &msg, Kind::Normal);
        }
        if !self.has_findings("machete") && rc != 0 {
            let note = format!("cargo machete failed: {}", tail_note(&log, 4));
            self.add("machete", "guardrails_setup", "", 0, &note, Kind::Hard);
        }
        self.pass_or_fail("machete", false, "");
    }

    /// Project rules plus the builtin rules whose `# requires: crate [>= x.y]`
    /// holds for this Cargo.lock. Returns the rule ids that ran.
    fn step_astgrep(&mut self) -> Vec<String> {
        let rules = self.run.join("sg/rules");
        if let Err(e) = fs::create_dir_all(&rules) {
            self.add(
                "ast-grep",
                "guardrails_setup",
                "",
                0,
                &format!("cannot create {} ({e})", tilde(&rules)),
                Kind::Hard,
            );
            self.step("ast-grep", "fail", "");
            return Vec::new();
        }
        let lock = read_doc(&self.root.join("Cargo.lock"));
        let mut ids = Vec::new();
        let mut files = 0_usize;
        let mut copy_failed = Vec::new();
        let mut copy = |name: String, text: &str| {
            if fs::write(rules.join(&name), text).is_ok() {
                files += 1;
                ids.extend(rule_ids(text));
            } else {
                copy_failed.push(name);
            }
        };
        if let Ok(dir) = fs::read_dir(self.gr.join("rules")) {
            let mut entries: Vec<PathBuf> = dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
            entries.sort();
            for p in entries {
                let yaml = p.extension().is_some_and(|e| e == "yml" || e == "yaml");
                if let (true, Some(name), Ok(text)) = (yaml, p.file_name(), fs::read_to_string(&p)) {
                    copy(name.to_string_lossy().into_owned(), &text);
                }
            }
        }
        // The compiled-in copy wins: editing the project's copy cannot turn a shipped
        // rule off. Other files there are extra version-gated rules.
        let mut builtin: BTreeMap<String, String> =
            BUILTIN_RULES.iter().map(|(n, t)| ((*n).to_owned(), (*t).to_owned())).collect();
        if let Ok(dir) = fs::read_dir(self.gr.join("builtin-rules")) {
            for e in dir.filter_map(Result::ok) {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.extension().is_some_and(|x| x == "yml" || x == "yaml")
                    && !builtin.contains_key(&name)
                    && let Ok(text) = fs::read_to_string(&p)
                {
                    builtin.insert(name, text);
                }
            }
        }
        for (name, text) in builtin {
            if requirement_holds(&text, lock.as_ref()) {
                copy(format!("builtin-{name}"), &text);
            }
        }
        for name in copy_failed {
            self.add(
                "ast-grep",
                "guardrails_setup",
                ".rust-guardrails/rules",
                0,
                &format!("cannot stage rule {name}"),
                Kind::Hard,
            );
        }
        let n = files;
        if n == 0 {
            self.step(
                "ast-grep",
                "skipped",
                "no rules apply (none in .rust-guardrails/rules/, no builtin rule matches Cargo.lock)",
            );
            return ids;
        }
        if !self.has_tool("ast-grep") {
            self.step("ast-grep", "skipped", "ast-grep not installed; run .rust-guardrails/install-tools.sh");
            return Vec::new();
        }
        let sgconfig = self.run.join("sg/sgconfig.yml");
        best_effort(fs::write(&sgconfig, "ruleDirs:\n  - rules\n"));
        progress(&format!("ast-grep rules ({n})"));
        let (json_log, log) = (self.log("ast-grep.jsonl"), self.log("ast-grep.log"));
        let rc = run_logged(
            cmd(&self.path_env, &self.root, "ast-grep").arg("scan").arg("-c").arg(&sgconfig).arg("--json=stream"),
            &json_log,
            Some(&log),
        )
        .unwrap_or(-1);
        let text = fs::read_to_string(&json_log).unwrap_or_default();
        let members = member_dirs(&self.meta);
        let mut found = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Json>(line) else {
                continue;
            };
            let file = self.rel(str_of(&v, "file"));
            if self.is_generated(&file) || in_foreign_package(&self.root, &members, &file) {
                continue;
            }
            let ln = v.pointer("/range/start/line").and_then(Json::as_u64).unwrap_or(0) + 1;
            found.push((str_of(&v, "ruleId").to_owned(), file, ln, str_of(&v, "message").to_owned()));
        }
        for (rule, file, ln, msg) in found {
            self.add("ast-grep", &rule, &file, ln, &msg, Kind::Normal);
        }
        let note = format!("{n} rules");
        if !self.has_findings("ast-grep") && rc != 0 && text.trim().is_empty() {
            let msg = format!("ast-grep failed (bad rule file?): {}", tail_note(&log, 4));
            self.add("ast-grep", "guardrails_setup", ".rust-guardrails/rules", 0, &msg, Kind::Hard);
            self.step("ast-grep", "fail", "");
        } else {
            self.pass_or_fail("ast-grep", false, &note);
        }
        ids
    }

    /// Mutation testing on the changed lines: each missed mutant is a code change
    /// no test notices. Advisory: it guides test writing and never blocks.
    fn step_mutants(&mut self, base: &str) {
        if !self.has_tool("cargo-mutants") {
            self.step("mutants", "skipped", "cargo-mutants not installed; run .rust-guardrails/install-tools.sh");
            return;
        }
        if !self.in_git() {
            self.step("mutants", "skipped", "needs a git repository to find changed lines");
            return;
        }
        let git = |args: &[&str]| output(cmd(&self.path_env, &self.root, "git").args(args));
        if git(&["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")]).is_none() {
            self.add("mutants", "guardrails_setup", "", 0, &format!("unknown git ref {base}"), Kind::Hard);
            self.step("mutants", "fail", "");
            return;
        }
        // Tracked changes plus untracked files, paths relative to the Cargo root.
        let mut diff = git(&["diff", "--relative", base, "--", "*.rs"]).unwrap_or_default();
        let untracked =
            git(&["-c", "core.quotePath=false", "ls-files", "-z", "--others", "--exclude-standard", "--", "*.rs"])
                .unwrap_or_default();
        for f in untracked.split('\0').filter(|s| !s.is_empty()) {
            // `git diff --no-index` exits 1 when files differ, so read stdout directly.
            if let Ok(o) =
                cmd(&self.path_env, &self.root, "git").args(["diff", "--no-index", "--", "/dev/null", f]).output()
            {
                diff.push_str(&String::from_utf8_lossy(&o.stdout));
            }
        }
        if diff.trim().is_empty() {
            self.step("mutants", "pass", &format!("no Rust changes vs {base}"));
            return;
        }
        let diff_file = self.run.join("mutants.diff");
        best_effort(fs::write(&diff_file, &diff));
        progress(&format!("cargo mutants on Rust changes vs {base} (one build and test run per mutant)"));
        let log = self.log("mutants.log");
        let mut c = self.cargo();
        c.arg("mutants").arg("--in-diff").arg(&diff_file).arg("--no-shuffle").arg("-o").arg(self.run.join("mut"));
        if self.cfg.nextest {
            c.arg("--test-tool=nextest");
        }
        match run_logged(&mut c, &log, None).unwrap_or(-1) {
            0 | 2 | 3 => {}
            4 => {
                self.add(
                    "mutants",
                    "test_failed",
                    "",
                    0,
                    "tests fail before any mutation; fix them first (check.sh)",
                    Kind::Hard,
                );
                self.step("mutants", "fail", "");
                return;
            }
            _ => {
                let note = format!("cargo mutants failed: {}", tail_note(&log, 4));
                self.add("mutants", "guardrails_setup", "", 0, &note, Kind::Hard);
                self.step("mutants", "fail", "");
                return;
            }
        }
        let missed = fs::read_to_string(self.run.join("mut/mutants.out/missed.txt")).unwrap_or_default();
        let mut n = 0;
        for line in missed.lines().filter(|l| !l.is_empty()) {
            // file:line:col: description
            let mut parts = line.splitn(4, ':');
            let (Some(f), Some(ln), Some(_col), Some(desc)) = (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if self.is_generated(f) {
                continue;
            }
            n += 1;
            let msg = format!("tests still pass after: {}", desc.trim());
            self.add("mutants", "mutant_missed", f, ln.parse().unwrap_or(0), &msg, Kind::Advisory);
        }
        let log_text = fs::read_to_string(&log).unwrap_or_default();
        let total = log_text
            .lines()
            .filter_map(|l| l.split_once(" mutants tested").map(|(n, _)| n.trim().to_owned()))
            .next_back()
            .unwrap_or_default();
        self.step("mutants", if n == 0 { "pass" } else { "fail" }, &format!("{n} missed of {total} mutants"));
    }

    /// Dedupe and decide blocking: hard always, advisory never; otherwise enforce
    /// mode, or the lint (or "deny" for deny::*) is in `enforced`.
    fn finalize(&mut self) {
        let mut seen = BTreeSet::new();
        self.findings.retain(|f| seen.insert(f.key()));
        self.findings.sort_by_key(Finding::key);
        let enforced: BTreeSet<&str> = self.cfg.enforced.iter().map(String::as_str).collect();
        for f in &mut self.findings {
            f.blocking = match f.kind {
                Kind::Hard => true,
                Kind::Advisory => false,
                Kind::Normal => {
                    self.cfg.mode == Mode::Enforce
                        || enforced.contains(f.lint.as_str())
                        || (f.lint.starts_with("deny::") && enforced.contains("deny"))
                }
            };
        }
    }

    /// Write the report and logs to the output dir.
    fn publish(&self, source: &str) -> Res<()> {
        let findings = Json::Array(self.findings.iter().map(Finding::to_json).collect());
        let steps = Json::Array(self.steps.iter().map(Step::to_json).collect());
        let all = Filter { limit: 0, ..Filter::default() };
        let full = report(&self.findings, &self.steps, source, &all, &self.cfg, &rel_out(&self.root, &self.out_dir));
        let files = [
            ("findings.json", findings.to_string()),
            ("steps.json", steps.to_string()),
            ("source", source.to_owned()),
            ("findings.toon", full),
        ];
        for (name, text) in files {
            let tmp = self.run.join(name);
            fs::write(&tmp, text)
                .and_then(|()| fs::rename(&tmp, self.out_dir.join(name)))
                .map_err(|e| Fail::new(format!("cannot write {name} in {} ({e})", tilde(&self.out_dir)), ""))?;
        }
        let (logs, old) = (self.out_dir.join("logs"), self.out_dir.join("logs.old"));
        best_effort(fs::remove_dir_all(&old));
        best_effort(fs::rename(&logs, &old));
        best_effort(fs::rename(&self.logs, &logs));
        best_effort(fs::remove_dir_all(&old));
        Ok(())
    }

    fn ratchet(&mut self, rule_ids: &[String]) -> Res<u8> {
        let compile = self.findings.iter().any(|f| {
            f.lint == "compile_error"
                || f.lint == "cargo"
                || (f.lint.len() == 5 && f.lint.starts_with('E') && f.lint[1..].bytes().all(|b| b.is_ascii_digit()))
        });
        if compile {
            return Err(Fail::new(
                "the project does not compile, so no check can be measured",
                "fix compile errors (check.sh fast), then rerun check.sh ratchet",
            ));
        }
        // A skipped step measured nothing: never enforce it, never switch to enforce.
        let skipped: Vec<String> = self.steps.iter().filter(|s| s.unmeasured()).map(|s| s.step.clone()).collect();
        let is_skipped = |s: &str| skipped.iter().any(|x| x == s);
        let mut candidates = lints::required_names();
        candidates.push("rustfmt".to_owned());
        if !is_skipped("deny") {
            candidates.push("deny".to_owned());
        }
        if !is_skipped("machete") {
            candidates.push("unused_dependency".to_owned());
        }
        if !is_skipped("ast-grep") {
            candidates.extend(rule_ids.iter().cloned());
        }
        let hit: BTreeSet<&str> = self.findings.iter().map(|f| f.lint.as_str()).collect();
        let deny_hit = hit.iter().any(|l| l.starts_with("deny::"));
        let mut enforced: BTreeSet<String> =
            candidates.into_iter().filter(|l| !hit.contains(l.as_str()) && !(l == "deny" && deny_hit)).collect();
        enforced.extend(self.cfg.enforced.iter().cloned());
        let n = enforced.len();
        self.cfg.set_enforced(enforced.into_iter().collect())?;
        let left = self.findings.iter().filter(|f| f.kind != Kind::Advisory).count();
        let skip_note = skipped.join(" ");
        let to_enforce = left == 0 && skipped.is_empty();
        if to_enforce {
            self.cfg.set_mode(Mode::Enforce)?;
        }
        let mut d = Doc::default();
        d.kv("ratchet", "done")
            .kv("mode", if to_enforce { "enforce" } else { "audit" })
            .kv("enforced", n)
            .kv("findings_left", left);
        let mut hints = Vec::new();
        if !skipped.is_empty() {
            d.kv("not_measured", skip_note.as_str());
            hints.push(format!(
                "Steps {skip_note} were skipped: run .rust-guardrails/install-tools.sh, then rerun ratchet"
            ));
        }
        if left > 0 {
            hints.push("Fix the next lint, then rerun `.rust-guardrails/check.sh ratchet`".to_owned());
        } else if skipped.is_empty() {
            hints.push("Every check is at zero: the project now runs in enforce mode; in CI run `check.sh all --require-mode enforce`".to_owned());
        }
        d.hints(&hints);
        print!("{}", d.finish());
        Ok(0)
    }
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    fs::OpenOptions::new().append(true).create(true).open(path)?.write_all(text.as_bytes())
}

fn read_doc(path: &Path) -> Option<DocumentMut> {
    fs::read_to_string(path).ok()?.parse().ok()
}

fn walk_rs(root: &Path, dir: &Path, target: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            if e.file_name() != ".git" && e.file_name() != "target" && p != target {
                walk_rs(root, &p, target, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs")
            && let Ok(r) = p.strip_prefix(root)
        {
            out.push(r.display().to_string());
        }
    }
}

/// Directories of the workspace's member packages.
fn member_dirs(meta: &Json) -> Vec<PathBuf> {
    packages(meta).iter().filter_map(|p| Path::new(str_of(p, "manifest_path")).parent().map(canonical)).collect()
}

/// True when `rel` sits in a Cargo package that is not a workspace member (a
/// vendored crate, a tool copied into `.claude/skills/`): cargo never compiles
/// it, so its lints cannot change this project's results. Files a member does
/// compile from there still come in through dep-info.
fn in_foreign_package(root: &Path, members: &[PathBuf], rel: &str) -> bool {
    let mut dir = root.join(rel);
    while dir.pop() && dir.starts_with(root) && dir != root {
        if dir.join("Cargo.toml").is_file() {
            return !members.contains(&canonical(&dir));
        }
    }
    false
}

fn canonical(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Tracked and untracked (not ignored) .rs files of the workspace's packages,
/// or every such .rs file outside a git repo.
pub fn source_files(path_env: &OsString, root: &Path, meta: &Json) -> Vec<String> {
    let target = PathBuf::from(str_of(meta, "target_directory"));
    let members = member_dirs(meta);
    let mut files = listed_rs(path_env, root, &target);
    files.retain(|f| !in_foreign_package(root, &members, f));
    files
}

fn listed_rs(path_env: &OsString, root: &Path, target: &Path) -> Vec<String> {
    let in_git = crate::util::succeeds(cmd(path_env, root, "git").args(["rev-parse", "--git-dir"]));
    let git = output(cmd(path_env, root, "git").args([
        "-c",
        "core.quotePath=false",
        "ls-files",
        "-z",
        "-co",
        "--exclude-standard",
        "--",
        "*.rs",
    ]));
    if let Some(list) = git.filter(|_| in_git) {
        return list.split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect();
    }
    let mut out = Vec::new();
    walk_rs(root, root, target, &mut out);
    out.sort();
    out
}

/// Project files listed in the dep-info (`.d`) files the last cargo check wrote:
/// `debug/deps/*.d` and, since cargo's newer build-dir layout,
/// `debug/build/<pkg>/<hash>/out/*.d`. Relative paths are relative to the root.
fn dep_info_sources(target: &Path, root: &Path) -> Vec<String> {
    let debug = target.join("debug");
    let mut d_files: Vec<PathBuf> = list(&debug.join("deps"));
    for pkg in list(&debug.join("build")) {
        for hash in list(&pkg) {
            d_files.extend(list(&hash.join("out")));
        }
    }
    let mut out = BTreeSet::new();
    for p in d_files.iter().filter(|p| p.extension().is_some_and(|x| x == "d")) {
        let Ok(text) = fs::read_to_string(p) else { continue };
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            // `out: dep dep`; spaces inside a path are escaped as `\ `.
            let Some((_, deps)) = line.split_once(": ") else { continue };
            let deps = deps.replace("\\ ", "\u{0}");
            for dep in deps.split(' ').filter(|d| !d.is_empty()) {
                let dep = PathBuf::from(dep.replace('\u{0}', " "));
                let abs = if dep.is_absolute() { dep } else { root.join(dep) };
                let data = abs.extension().is_some_and(|x| x == "toml" || x == "lock");
                if data || abs.starts_with(target) || !abs.is_file() {
                    continue;
                }
                if let Ok(rel) = abs.strip_prefix(root) {
                    out.insert(rel.display().to_string());
                }
            }
        }
    }
    out.into_iter().collect()
}

fn list(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default()
}

/// `.cargo/config[.toml]` in the root and every parent, plus `$CARGO_HOME`.
fn cargo_configs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = root.ancestors().map(|d| d.join(".cargo")).collect();
    let cargo_home =
        std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| crate::util::home().map(|h| h.join(".cargo")));
    if let Some(h) = cargo_home
        && !dirs.contains(&h)
    {
        dirs.push(h);
    }
    dirs.iter().flat_map(|d| [d.join("config.toml"), d.join("config")]).filter(|p| p.is_file()).collect()
}

/// clippy.toml keys that raise thresholds or allow-lists of shipped lints.
const LOOSENING_CLIPPY_KEYS: [&str; 4] =
    ["max-fn-params-bools", "max-struct-bools", "future-size-threshold", "allowed-wildcard-imports"];

/// Commands the gate runs through cargo; an alias with these names replaces them.
const GATE_COMMANDS: [&str; 7] = ["clippy", "fmt", "test", "nextest", "deny", "machete", "mutants"];

/// A rustc argument that allows or caps lints, or reads more arguments from a file.
fn bad_flag(arg: &str) -> bool {
    arg.starts_with("-A")
        || arg == "--allow"
        || arg.starts_with("--allow=")
        || arg.starts_with("--cap-lints")
        || arg.starts_with('@')
        || arg.starts_with("-Zcrate-attr")
}

/// A compiler wrapper the gate trusts (build caches).
fn trusted_wrapper(v: &str) -> bool {
    v.is_empty() || Path::new(v).file_name().is_some_and(|n| n == "sccache")
}

fn env_issue(k: &str, v: &str) -> Option<String> {
    let flags = matches!(k, "RUSTFLAGS" | "CARGO_BUILD_RUSTFLAGS")
        || (k.starts_with("CARGO_TARGET_") && k.ends_with("_RUSTFLAGS"));
    if flags && v.split_whitespace().any(bad_flag) {
        return Some(format!("{k} allows or caps lints: {v}"));
    }
    if k == "CARGO_ENCODED_RUSTFLAGS" && v.split('\u{1f}').any(bad_flag) {
        return Some(format!("{k} allows or caps lints"));
    }
    let wrapper = matches!(
        k,
        "RUSTC_WRAPPER"
            | "RUSTC_WORKSPACE_WRAPPER"
            | "CARGO_BUILD_RUSTC_WRAPPER"
            | "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER"
    );
    if (wrapper && !trusted_wrapper(v)) || (matches!(k, "RUSTC" | "CARGO_BUILD_RUSTC") && !v.is_empty()) {
        return Some(format!("{k} replaces or wraps the compiler the gate runs: {v}"));
    }
    let alias = k.strip_prefix("CARGO_ALIAS_").map(|a| a.to_lowercase().replace('_', "-"));
    if alias.is_some_and(|a| GATE_COMMANDS.contains(&a.as_str())) {
        return Some(format!("{k} replaces a command the gate runs"));
    }
    None
}

fn strings_of(item: &toml_edit::Item) -> Vec<String> {
    if let Some(s) = item.as_str() {
        return s.split_whitespace().map(str::to_owned).collect();
    }
    item.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn collect_rustflags(item: &toml_edit::Item, out: &mut Vec<String>) {
    let Some(t) = item.as_table_like() else { return };
    for (k, v) in t.iter() {
        if k == "rustflags" {
            out.extend(strings_of(v));
        } else {
            collect_rustflags(v, out);
        }
    }
}

/// Problems in one cargo config file, read as TOML (so escapes and comments do not matter).
fn cargo_config_issues(text: &str) -> Vec<String> {
    let doc: DocumentMut = match text.parse() {
        Ok(d) => d,
        Err(e) => return vec![format!("cannot parse ({e}), so the gate cannot check it")],
    };
    let mut issues = Vec::new();
    let mut flags = Vec::new();
    collect_rustflags(doc.as_item(), &mut flags);
    if flags.iter().any(|f| bad_flag(f)) {
        issues.push("rustflags allow or cap lints (or read flags from an @file)".to_owned());
    }
    if doc.get("include").is_some() {
        issues.push("include loads cargo config the gate does not check; inline it".to_owned());
    }
    if let Some(build) = doc.get("build") {
        for key in ["rustc-wrapper", "rustc-workspace-wrapper"] {
            if let Some(v) = build.get(key).and_then(toml_edit::Item::as_str)
                && !trusted_wrapper(v)
            {
                issues.push(format!("build.{key} wraps the compiler the gate runs: {v}"));
            }
        }
        if build.get("rustc").is_some() {
            issues.push("build.rustc replaces the compiler the gate runs".to_owned());
        }
    }
    if let Some(env) = doc.get("env").and_then(toml_edit::Item::as_table_like) {
        for (k, _) in env.iter() {
            if k.contains("RUSTFLAGS") || k.starts_with("RUSTC") || k.starts_with("CLIPPY_") {
                issues.push(format!("[env] {k} changes how the gate's compiler runs"));
            }
        }
    }
    if let Some(aliases) = doc.get("alias").and_then(toml_edit::Item::as_table_like) {
        for (name, _) in aliases.iter() {
            if GATE_COMMANDS.contains(&name) {
                issues.push(format!("alias {name} replaces a command the gate runs"));
            }
        }
    }
    issues
}

/// "1.80.1" below 1.81 -> true. Unparsable versions are not below.
fn version_below(v: &str, major: u64, minor: u64) -> bool {
    let mut it = v.split('.').map(|p| p.parse::<u64>().ok());
    match (it.next().flatten(), it.next().flatten().or(Some(0))) {
        (Some(a), Some(b)) => (a, b) < (major, minor),
        _ => false,
    }
}

/// Top-level `id:` values of every document in a rule file.
fn rule_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| ["id:", "\"id\":", "'id':"].iter().find_map(|k| l.strip_prefix(k)))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
        .filter(|v| !v.is_empty())
        .collect()
}

/// `# requires: crate [>= x.y]` holds for Cargo.lock (no line: always).
fn requirement_holds(rule: &str, lock: Option<&DocumentMut>) -> bool {
    let Some(req) = rule.lines().find_map(|l| l.strip_prefix("# requires:")) else {
        return true;
    };
    let mut parts = req.split_whitespace();
    let Some(name) = parts.next() else {
        return true;
    };
    let min = match (parts.next(), parts.next()) {
        (Some(">="), Some(v)) => Some(v),
        _ => None,
    };
    let Some(pkgs) = lock.and_then(|l| l.get("package")).and_then(toml_edit::Item::as_array_of_tables) else {
        return false;
    };
    pkgs.iter().any(|p| {
        p.get("name").and_then(toml_edit::Item::as_str) == Some(name)
            && min.is_none_or(|m| {
                let have = p.get("version").and_then(toml_edit::Item::as_str).unwrap_or_default();
                let mut want = m.split('.').map(|x| x.parse::<u64>().unwrap_or(0));
                let (wa, wb) = (want.next().unwrap_or(0), want.next().unwrap_or(0));
                !version_below(have, wa, wb)
            })
    })
}

fn report(all: &[Finding], steps: &[Step], source: &str, filter: &Filter, cfg: &Config, out: &str) -> String {
    let blocking = all.iter().filter(|f| f.blocking).count();
    let sel: Vec<&Finding> = all
        .iter()
        .filter(|f| {
            (filter.lint.is_empty() || f.lint == filter.lint)
                && (filter.path.is_empty() || f.file.starts_with(&filter.path))
        })
        .collect();
    let mut sorted = sel.clone();
    sorted.sort_by(|a, b| (!a.blocking, &a.lint, &a.file, a.line).cmp(&(!b.blocking, &b.lint, &b.file, b.line)));
    let shown: Vec<&Finding> = if filter.limit == 0 { sorted } else { sorted.into_iter().take(filter.limit).collect() };
    let mut filters = Vec::new();
    if !filter.lint.is_empty() {
        filters.push(format!("lint={}", filter.lint));
    }
    if !filter.path.is_empty() {
        filters.push(format!("path={}", filter.path));
    }

    let mut d = Doc::default();
    d.kv("check", if blocking == 0 { "pass" } else { "fail" })
        .kv("source", source)
        .kv("mode", cfg.mode.as_str())
        .kv("exceptions", cfg.exceptions.len())
        .list("generated", &cfg.generated);
    if !steps.is_empty() {
        let rows: Vec<Vec<Cell>> =
            steps.iter().map(|s| vec![Cell::from(&s.step), Cell::from(&s.status), Cell::from(&s.note)]).collect();
        d.table("steps", &["step", "status", "note"], &rows);
    }
    d.kv("total", all.len()).kv("blocking", blocking);
    if !filters.is_empty() {
        d.kv("filter", filters.join(" ")).kv("matching", sel.len());
    }
    d.kv("shown", shown.len());
    let rows: Vec<Vec<Cell>> = shown
        .iter()
        .map(|f| {
            let line = if f.line == 0 { Cell::from("") } else { Cell::from(f.line) };
            vec![Cell::from(&f.lint), Cell::from(&f.file), line, Cell::from(&f.message)]
        })
        .collect();
    d.table("findings", &["lint", "file", "line", "message"], &rows);
    if !sel.is_empty() {
        let mut by: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for f in &sel {
            let e = by.entry(f.lint.as_str()).or_default();
            e.0 += 1;
            e.1 += usize::from(f.blocking);
        }
        let mut counts: Vec<(&str, (usize, usize))> = by.into_iter().collect();
        counts.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
        let rows: Vec<Vec<Cell>> =
            counts.iter().map(|(l, (n, b))| vec![Cell::from(*l), Cell::from(*n), Cell::from(*b)]).collect();
        d.table("by_lint", &["lint", "count", "blocking"], &rows);
    }
    let mut hints = Vec::new();
    if source == "mutants" {
        if !all.is_empty() {
            hints.push(
                "Each row is a change no test noticed: add a test that fails on it, then rerun `check.sh mutants`"
                    .to_owned(),
            );
        }
        hints.push(format!("Full report: {out}/mutants.toon, mutant diffs: {out}/logs/mutants.log"));
    } else {
        if sel.len() > shown.len() {
            hints.push(format!("Run `.rust-guardrails/check.sh findings --limit 0` to show all {}", sel.len()));
        }
        if !all.is_empty() {
            hints.push(
                "Run `.rust-guardrails/check.sh findings --lint <lint>` or `--path <dir>` for one slice".to_owned(),
            );
            if cfg.mode == Mode::Audit {
                hints.push("After fixing a batch, run `.rust-guardrails/check.sh ratchet`".to_owned());
            }
            hints.push(format!("Full report: {out}/findings.toon, logs: {out}/logs/"));
        }
    }
    d.hints(&hints);
    d.finish()
}

#[cfg(test)]
mod tests {
    use super::{cargo_config_issues, env_issue, requirement_holds, version_below};
    use toml_edit::DocumentMut;

    #[test]
    fn cargo_config_is_read_as_toml() {
        let bad = [
            "[build]\nrustflags = [\"-Aclippy::unwrap_used\"]\n",
            "[build]\nrustflags = \"-C debuginfo=0 -Aclippy::unwrap_used\"\n",
            "[build]\nrustflags = [\"\\u002dAclippy::unwrap_used\"]\n",
            "[target.x86_64-unknown-linux-gnu]\nrustflags = [\"--cap-lints=allow\"]\n",
            "[build]\nrustflags = [\"@.cargo/flags\"]\n",
            "[build]\nrustc-wrapper = \".cargo/w.sh\"\n",
            "include = [{ path = \"more.toml\" }]\n",
            "[env]\nCLIPPY_CONF_DIR = { value = \".cargo\", relative = true, force = true }\n",
            "[alias]\nclippy = \"check\"\n",
            "not toml [",
        ];
        for b in bad {
            assert!(!cargo_config_issues(b).is_empty(), "{b}");
        }
        let fine = "# never pass -A warnings or --cap-lints here\n[build]\nrustflags = [\"-Ctarget-cpu=native\"]\nrustc-wrapper = \"sccache\"\n";
        assert!(cargo_config_issues(fine).is_empty());
    }

    #[test]
    fn env_checks() {
        assert!(env_issue("RUSTFLAGS", "--cap-lints allow").is_some());
        assert!(env_issue("CARGO_ENCODED_RUSTFLAGS", "-C\u{1f}opt-level=1\u{1f}-Awarnings").is_some());
        assert!(env_issue("CARGO_ALIAS_CLIPPY", "check").is_some());
        assert!(env_issue("RUSTC_WRAPPER", "/tmp/w.sh").is_some());
        assert!(env_issue("RUSTC_WRAPPER", "/usr/bin/sccache").is_none());
        assert!(env_issue("RUSTFLAGS", "-Ctarget-cpu=native").is_none());
    }

    #[test]
    fn msrv_compare() {
        assert!(version_below("1.80.1", 1, 81));
        assert!(version_below("1.70", 1, 81));
        assert!(!version_below("1.81", 1, 81));
        assert!(!version_below("2", 1, 81));
        assert!(!version_below("x", 1, 81));
    }

    #[test]
    fn rule_requirements_read_cargo_lock() {
        let lock: DocumentMut = "[[package]]\nname = \"axum\"\nversion = \"0.8.4\"\n\n[[package]]\nname = \"sqlx-sqlite\"\nversion = \"0.9.1\"\n".parse().unwrap();
        assert!(requirement_holds("# requires: axum >= 0.8\nid: a\n", Some(&lock)));
        assert!(!requirement_holds("# requires: axum >= 0.9\nid: a\n", Some(&lock)));
        assert!(requirement_holds("# requires: sqlx-sqlite\nid: s\n", Some(&lock)));
        assert!(!requirement_holds("# requires: tokio\nid: t\n", Some(&lock)));
        assert!(!requirement_holds("# requires: axum\n", None));
        assert!(requirement_holds("id: plain\n", None));
    }
}
