//! `setup`: make the Rust project in the current directory agent-ready.
//! Idempotent: reruns refresh managed files and never overwrite project-owned ones.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use toml_edit::DocumentMut;

use crate::check::{builtin_rules, metadata, target_dir};
use crate::config::{self, Config, Mode};
use crate::lints;
use crate::toon::{Cell, Doc};
use crate::util::{
    Fail, Res, best_effort, cmd, output, progress, succeeds, tilde, tool_path, which, write_through,
};

const USAGE: &str = "\
rust-guardrails setup: make the Rust project in the current directory agent-ready.
Idempotent: reruns refresh managed files and never overwrite project-owned ones.

Usage: setup.sh [--mode auto|audit|enforce] [--ci] [--no-install]
  --mode MODE   auto (default): measure the full gate; enforce if zero findings, else audit
  --ci          also write .github/workflows/rust-guardrails.yml
  --no-install  skip installing tools (they must already be on PATH)
  --ratchet     same as .rust-guardrails/check.sh ratchet
  -h, --help    this help
Exit: 0 = done, 1 = error, 2 = usage error.
";

const CHECK_SHIM: &str = include_str!("../templates/check.sh");
const TOOLS_SHIM: &str = include_str!("../templates/install-tools.sh");
const CLIPPY: &str = include_str!("../templates/clippy.toml");
const DENY: &str = include_str!("../templates/deny.toml");
const LEFTHOOK: &str = include_str!("../templates/lefthook.yml");
const CI: &str = include_str!("../templates/ci.yml");
const AGENTS_BLOCK: &str = include_str!("../templates/agents-block.md");
const SGCONFIG: &str = include_str!("../templates/sgconfig.yml");
const RULES_README: &str = include_str!("../templates/rules-README.md");
const START: &str = "<!-- rust-guardrails:start -->";
const END: &str = "<!-- rust-guardrails:end -->";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeArg {
    Auto,
    Fixed(Mode),
}

struct Args {
    mode: ModeArg,
    ratchet: bool,
    ci: bool,
    install: bool,
}

fn parse_args(args: &[String]) -> Res<Option<Args>> {
    let mut a = Args {
        mode: ModeArg::Auto,
        ratchet: false,
        ci: false,
        install: true,
    };
    let mut mode_set = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--mode" => {
                let v = it
                    .next()
                    .ok_or_else(|| Fail::usage("--mode needs auto, audit or enforce", ""))?;
                a.mode = match v.as_str() {
                    "auto" => ModeArg::Auto,
                    other => ModeArg::Fixed(Mode::parse(other).ok_or_else(|| {
                        Fail::usage(
                            format!("--mode must be auto, audit or enforce (got {other})"),
                            "",
                        )
                    })?),
                };
                mode_set = true;
            }
            "--ratchet" => a.ratchet = true,
            "--ci" => a.ci = true,
            "--no-install" => a.install = false,
            "-h" | "--help" => return Ok(None),
            other => {
                return Err(Fail::usage(
                    format!("unknown flag {other}"),
                    "setup.sh [--mode auto|audit|enforce] [--ci] [--no-install] [--ratchet]",
                ));
            }
        }
    }
    if a.ratchet && mode_set {
        return Err(Fail::usage(
            "--ratchet and --mode cannot be combined",
            "ratchet decides the mode itself; run them separately",
        ));
    }
    Ok(Some(a))
}

pub fn main(args: &[String]) -> u8 {
    match parse_args(args) {
        Ok(None) => {
            print!("{USAGE}");
            0
        }
        Ok(Some(a)) => match run(&a) {
            Ok(code) => code,
            Err(f) => f.print(),
        },
        Err(f) => f.print(),
    }
}

struct Action {
    file: String,
    action: &'static str,
    note: String,
}

struct Setup {
    root: PathBuf,
    gr: PathBuf,
    path_env: OsString,
    actions: Vec<Action>,
}

impl Setup {
    fn act(&mut self, file: &str, action: &'static str, note: &str) {
        self.actions.push(Action {
            file: file.to_owned(),
            action,
            note: note.to_owned(),
        });
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .map_or_else(|_| tilde(p), |r| r.display().to_string())
    }

    fn write(&self, path: &Path, content: &str) -> Res<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| Fail::new(format!("cannot create {} ({e})", self.rel(dir)), ""))?;
        }
        write_through(path, content)
            .map_err(|e| Fail::new(format!("cannot write {} ({e})", self.rel(path)), ""))
    }

    /// Owned by rust-guardrails, refreshed on every run.
    fn managed(&mut self, rel: &str, content: &str, executable: bool) -> Res<()> {
        let path = self.gr.join(rel);
        let shown = format!(".rust-guardrails/{rel}");
        let current = fs::read_to_string(&path).ok();
        if current.as_deref() == Some(content) {
            self.act(&shown, "unchanged", "managed");
        } else {
            self.write(&path, content)?;
            self.act(
                &shown,
                if current.is_some() {
                    "updated"
                } else {
                    "created"
                },
                "managed",
            );
        }
        if executable {
            use std::os::unix::fs::PermissionsExt as _;
            best_effort(fs::set_permissions(
                &path,
                fs::Permissions::from_mode(0o755),
            ));
        }
        Ok(())
    }

    /// Project-owned: written only when absent.
    fn owned(&mut self, path: &Path, content: &str) -> Res<()> {
        let shown = self.rel(path);
        if fs::symlink_metadata(path).is_ok() {
            self.act(&shown, "kept", "exists; left untouched");
        } else {
            self.write(path, content)?;
            self.act(&shown, "created", "");
        }
        Ok(())
    }

    fn manifests_valid(&self) -> bool {
        succeeds(cmd(&self.path_env, &self.root, "cargo").args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
        ]))
    }

    /// Write `new` to a manifest; rolled back if cargo can no longer read the manifests.
    fn edit_manifest(&self, path: &Path, old: &str, new: &str) -> bool {
        if write_through(path, new).is_err() {
            return false;
        }
        if self.manifests_valid() {
            return true;
        }
        best_effort(write_through(path, old));
        false
    }

    fn merge_lints(&mut self, manifest: &Path, prefix: &str) {
        let shown = self.rel(manifest);
        let old = fs::read_to_string(manifest).unwrap_or_default();
        let paste = format!("merge .rust-guardrails/lints-{prefix}.toml by hand");
        match lints::merge(&old, prefix) {
            None => self.act(
                &shown,
                "kept",
                &format!("[{prefix}] is not a table setup can edit; {paste}"),
            ),
            Some(new) if new == old => {
                self.act(&shown, "unchanged", &format!("[{prefix}] complete"))
            }
            Some(new) => {
                if self.edit_manifest(manifest, &old, &new) {
                    self.act(
                        &shown,
                        "updated",
                        &format!("added missing lints to [{prefix}]"),
                    );
                } else {
                    self.act(
                        &shown,
                        "kept",
                        &format!("could not merge into [{prefix}] safely; {paste}"),
                    );
                }
            }
        }
    }

    fn lints(&mut self, meta: &Json) -> Res<()> {
        for prefix in ["lints", "workspace.lints"] {
            self.managed(
                &format!("lints-{prefix}.toml"),
                &lints::paste_block(prefix),
                false,
            )?;
        }
        let root_manifest = self.root.join("Cargo.toml");
        let root_doc = read_doc(&root_manifest)
            .ok_or_else(|| Fail::new("cannot parse Cargo.toml", "run cargo metadata to see why"))?;
        let members: Vec<PathBuf> = packages(meta)
            .iter()
            .map(|p| PathBuf::from(str_of(p, "manifest_path")))
            .collect();
        let root_is_package = root_doc.get("package").is_some();
        let workspace = members.len() > 1
            || !root_is_package
            || lints::inherits_workspace(&root_doc)
            || lints::table_at(&root_doc, "workspace.lints").is_some();
        if !workspace {
            self.merge_lints(&root_manifest, "lints");
            return Ok(());
        }
        self.merge_lints(&root_manifest, "workspace.lints");
        for m in members {
            let shown = self.rel(&m);
            let text = fs::read_to_string(&m).unwrap_or_default();
            let Ok(doc) = text.parse::<DocumentMut>() else {
                self.act(&shown, "kept", "cannot parse this manifest");
                continue;
            };
            if lints::inherits_workspace(&doc) {
                self.act(&shown, "unchanged", "inherits [workspace.lints]");
            } else if doc.get("lints").is_some() {
                self.act(&shown, "kept", "has its own [lints]; drift checks it");
            } else {
                let sep = if text.ends_with('\n') || text.is_empty() {
                    ""
                } else {
                    "\n"
                };
                let new = format!("{text}{sep}\n[lints]\nworkspace = true\n");
                if self.edit_manifest(&m, &text, &new) {
                    self.act(&shown, "updated", "[lints] workspace = true");
                } else {
                    self.act(
                        &shown,
                        "kept",
                        "could not add [lints] workspace = true safely",
                    );
                }
            }
        }
        Ok(())
    }

    fn git_hooks_and_ci(&mut self, ci: bool) -> Res<()> {
        let (path_env, root) = (self.path_env.clone(), self.root.clone());
        let git = |args: &[&str]| {
            output(cmd(&path_env, &root, "git").args(args)).map(|s| s.trim().to_owned())
        };
        let top = git(&["rev-parse", "--show-toplevel"]).filter(|t| !t.is_empty());
        let Some(top) = top else {
            self.act(
                "lefthook.yml",
                "skipped",
                "not a git repository; rerun setup after git init",
            );
            if ci {
                self.act(
                    ".github/workflows",
                    "skipped",
                    "not a git repository; --ci wrote nothing",
                );
            }
            return Ok(());
        };
        if fs::canonicalize(&top).ok() != fs::canonicalize(&self.root).ok() {
            self.act("lefthook.yml", "skipped", "Cargo root is inside a larger git repo; add the jobs from templates/lefthook.yml to that repo's hook config with root set");
            if ci {
                self.act(".github/workflows", "skipped", "Cargo root is inside a larger git repo; add the steps from templates/ci.yml to that repo's workflow with working-directory set");
            }
            return Ok(());
        }
        let configs = ["lefthook", ".lefthook", ".config/lefthook"]
            .iter()
            .flat_map(|b| ["yml", "yaml", "toml", "json"].map(|e| format!("{b}.{e}")))
            .find(|c| self.root.join(c).exists());
        match configs {
            Some(c)
                if fs::read_to_string(self.root.join(&c))
                    .unwrap_or_default()
                    .contains("rust-guardrails/check.sh") =>
            {
                self.act(&c, "unchanged", "has rust-guardrails jobs");
            }
            Some(c) => self.act(
                &c,
                "kept",
                "has no rust-guardrails jobs; add them from templates/lefthook.yml",
            ),
            None => self.owned(&root.join("lefthook.yml"), LEFTHOOK)?,
        }
        let hooks =
            git(&["rev-parse", "--git-path", "hooks"]).unwrap_or_else(|| ".git/hooks".to_owned());
        let hooks_dir = if Path::new(&hooks).is_absolute() {
            PathBuf::from(&hooks)
        } else {
            self.root.join(&hooks)
        };
        let foreign: Vec<&str> = ["pre-commit", "pre-push"]
            .into_iter()
            .filter(|h| {
                fs::read_to_string(hooks_dir.join(h)).is_ok_and(|t| !t.contains("lefthook"))
            })
            .collect();
        if git(&["config", "--get", "core.hooksPath"]).is_some_and(|p| !p.is_empty()) {
            self.act(
                ".git/hooks",
                "skipped",
                "core.hooksPath is set; add the rust-guardrails jobs to that hook manager",
            );
        } else if !foreign.is_empty() {
            self.act(".git/hooks", "skipped", &format!("existing hand-written hooks: {}; move them into lefthook, then run lefthook install", foreign.join(" ")));
        } else if which(&self.path_env, "lefthook").is_none() {
            self.act(
                ".git/hooks",
                "skipped",
                "lefthook not installed; run .rust-guardrails/install-tools.sh",
            );
        } else if succeeds(cmd(&self.path_env, &self.root, "lefthook").arg("install")) {
            self.act(
                ".git/hooks",
                "installed",
                "lefthook pre-commit and pre-push",
            );
        } else {
            self.act(
                ".git/hooks",
                "skipped",
                "lefthook install failed; run it to see why",
            );
        }
        if ci {
            self.owned(&root.join(".github/workflows/rust-guardrails.yml"), CI)?;
        }
        let wf_dir = self.root.join(".github/workflows");
        let mut workflows: Vec<PathBuf> = fs::read_dir(&wf_dir)
            .map(|d| {
                d.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
                    .collect()
            })
            .unwrap_or_default();
        workflows.sort();
        for wf in workflows {
            if !fs::read_to_string(&wf)
                .unwrap_or_default()
                .contains("rust-guardrails/check.sh")
            {
                let shown = self.rel(&wf);
                self.act(
                    &shown,
                    "note",
                    "does not call .rust-guardrails/check.sh, so CI and local results can differ",
                );
            }
        }
        Ok(())
    }

    /// Refresh only a well-formed marked block; append one when there is none.
    fn agents_md(&mut self) -> Res<()> {
        let path = self.root.join("AGENTS.md");
        let Ok(text) = fs::read_to_string(&path) else {
            if fs::symlink_metadata(&path).is_ok() {
                self.act("AGENTS.md", "kept", "cannot read it (broken symlink?); add the block from templates/agents-block.md");
                return Ok(());
            }
            self.write(&path, AGENTS_BLOCK)?;
            self.act("AGENTS.md", "created", "");
            return Ok(());
        };
        let new = agents_update(&text);
        match new {
            AgentsUpdate::Damaged => self.act("AGENTS.md", "kept", "rust-guardrails markers are damaged (need one start before one end); fix them by hand"),
            AgentsUpdate::Same => self.act("AGENTS.md", "unchanged", "block current"),
            AgentsUpdate::New(t, appended) => {
                self.write(&path, &t)?;
                self.act("AGENTS.md", "updated", if appended { "appended rust-guardrails block" } else { "refreshed rust-guardrails block" });
            }
        }
        Ok(())
    }
}

enum AgentsUpdate {
    Same,
    Damaged,
    /// New text; true when the block was appended.
    New(String, bool),
}

fn agents_update(text: &str) -> AgentsUpdate {
    let starts = text.matches(START).count();
    let ends = text.matches(END).count();
    if starts == 0 && ends == 0 {
        let sep = if text.ends_with('\n') || text.is_empty() {
            ""
        } else {
            "\n"
        };
        return AgentsUpdate::New(format!("{text}{sep}\n{AGENTS_BLOCK}"), true);
    }
    let (Some(s), Some(e)) = (text.find(START), text.find(END)) else {
        return AgentsUpdate::Damaged;
    };
    if starts != 1 || ends != 1 || s > e {
        return AgentsUpdate::Damaged;
    }
    // Replace from the start of the start line through the end of the end line.
    let line_start = text[..s].rfind('\n').map_or(0, |i| i + 1);
    let after_end = e + END.len();
    let line_end = text[after_end..]
        .find('\n')
        .map_or(text.len(), |i| after_end + i + 1);
    let new = format!("{}{AGENTS_BLOCK}{}", &text[..line_start], &text[line_end..]);
    if new == text {
        AgentsUpdate::Same
    } else {
        AgentsUpdate::New(new, false)
    }
}

fn read_doc(path: &Path) -> Option<DocumentMut> {
    fs::read_to_string(path).ok()?.parse().ok()
}

fn packages(meta: &Json) -> &[Json] {
    meta.get("packages")
        .and_then(Json::as_array)
        .map_or(&[], Vec::as_slice)
}

fn str_of<'a>(v: &'a Json, k: &str) -> &'a str {
    v.get(k).and_then(Json::as_str).unwrap_or_default()
}

fn has_dep(meta: &Json, name: &str) -> bool {
    packages(meta).iter().any(|p| {
        p.get("dependencies")
            .and_then(Json::as_array)
            .is_some_and(|ds| ds.iter().any(|d| str_of(d, "name") == name))
    })
}

/// Loco: SeaORM entities under src/models/_entities are generated.
fn generated_globs(root: &Path, meta: &Json) -> Vec<String> {
    if !has_dep(meta, "loco-rs") {
        return Vec::new();
    }
    packages(meta)
        .iter()
        .filter_map(|p| {
            Path::new(str_of(p, "manifest_path"))
                .parent()
                .map(Path::to_path_buf)
        })
        .filter(|d| d.join("src/models/_entities").is_dir())
        .map(|d| {
            let rel = d
                .strip_prefix(root)
                .map(|r| r.display().to_string())
                .unwrap_or_default();
            if rel.is_empty() {
                "src/models/_entities/**".to_owned()
            } else {
                format!("{rel}/src/models/_entities/**")
            }
        })
        .collect()
}

fn run(a: &Args) -> Res<u8> {
    let path_env = tool_path();
    if which(&path_env, "cargo").is_none() {
        return Err(Fail::new(
            "cargo not found",
            "install Rust from https://rustup.rs",
        ));
    }
    let here = std::env::current_dir()
        .map_err(|e| Fail::new(format!("no current directory ({e})"), ""))?;
    let manifest = output(cmd(&path_env, &here, "cargo").args([
        "locate-project",
        "--workspace",
        "--message-format",
        "plain",
    ]))
    .map(|s| PathBuf::from(s.trim()))
    .ok_or_else(|| {
        Fail::new(
            "no Cargo project here",
            "run setup.sh from inside a Rust project",
        )
    })?;
    let root = manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Fail::new("no Cargo project here", ""))?;
    let gr = root.join(".rust-guardrails");
    let exe = std::env::current_exe().map_err(|e| {
        Fail::new(
            format!("cannot locate the rust-guardrails binary ({e})"),
            "",
        )
    })?;

    if a.ratchet {
        if !gr.join("config.toml").is_file() {
            return Err(Fail::new(
                "rust-guardrails is not set up here",
                "run setup.sh first",
            ));
        }
        let args = [
            "--root".to_owned(),
            root.display().to_string(),
            "ratchet".to_owned(),
        ];
        return Ok(crate::check::main(&args));
    }
    if a.install {
        progress("installing tools");
        let mut err = std::io::stderr();
        if !crate::tools::install(false, &mut err) {
            return Err(Fail::new(
                "tool installation failed",
                "see the output above",
            ));
        }
    }

    let meta = metadata(&path_env, &root)?;
    let mut s = Setup {
        root: root.clone(),
        gr: gr.clone(),
        path_env,
        actions: Vec::new(),
    };

    // Managed files in .rust-guardrails/.
    let version = env!("CARGO_PKG_VERSION");
    s.managed(
        "check.sh",
        &CHECK_SHIM.replace("__VERSION__", version),
        true,
    )?;
    s.managed(
        "install-tools.sh",
        &TOOLS_SHIM.replace("__VERSION__", version),
        true,
    )?;
    s.managed("lints.toml", lints::TEMPLATE, false)?;
    s.managed("sgconfig.yml", SGCONFIG, false)?;
    s.managed("rules/README.md", RULES_README, false)?;
    for (name, text) in builtin_rules() {
        s.managed(&format!("builtin-rules/{name}"), text, false)?;
    }
    // Left by the shell version (0.2); nothing reads it now.
    if gr.join("toon.jq").is_file() && fs::remove_file(gr.join("toon.jq")).is_ok() {
        s.act(".rust-guardrails/toon.jq", "removed", "no longer used");
    }

    s.lints(&meta)?;

    // clippy.toml
    if root.join("clippy.toml").exists() || root.join(".clippy.toml").exists() {
        s.act(
            "clippy.toml",
            "kept",
            "exists; compare with the rust-guardrails templates/clippy.toml",
        );
    } else {
        let mut text = CLIPPY.to_owned();
        if has_dep(&meta, "tokio") {
            text.push_str("\n# Blocking calls stall the async runtime.\ndisallowed-methods = [\n  { path = \"std::thread::sleep\", reason = \"blocks the tokio runtime; use tokio::time::sleep\" },\n]\n");
        }
        s.write(&root.join("clippy.toml"), &text)?;
        s.act("clippy.toml", "created", "");
    }
    s.owned(&root.join("deny.toml"), DENY)?;
    s.git_hooks_and_ci(a.ci)?;
    s.agents_md()?;

    // Config and mode.
    let cfg_path = gr.join("config.toml");
    let new_cfg = !cfg_path.is_file();
    if new_cfg {
        let globs = generated_globs(&root, &meta);
        s.write(&cfg_path, &config::initial(&globs))?;
        let note = format!("generated = [{}]", globs.join(", "));
        s.act(".rust-guardrails/config.toml", "created", &note);
    }
    let mut cfg = Config::load(&cfg_path)?;
    let reason = match a.mode {
        ModeArg::Fixed(m) => {
            cfg.set_mode(m)?;
            format!("set by --mode {}", m.as_str())
        }
        ModeArg::Auto if new_cfg => {
            progress(
                "measuring the full gate to choose the mode (fmt, clippy, drift, tests, deny, machete)",
            );
            let out = target_dir(&meta);
            best_effort(fs::remove_file(out.join("findings.json")));
            best_effort(
                std::process::Command::new(&exe)
                    .args(["check", "--root"])
                    .arg(&root)
                    .arg("all")
                    .stdout(std::process::Stdio::null())
                    .status(),
            );
            let read = |f: &str| {
                fs::read_to_string(out.join(f))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            };
            let findings = read("findings.json").ok_or_else(|| {
                Fail::new(
                    "check produced no report",
                    "run .rust-guardrails/check.sh to see why",
                )
            })?;
            let n = findings.as_array().map_or(0, |fs| {
                fs.iter()
                    .filter(|f| str_of(f, "kind") != "advisory")
                    .count()
            });
            let skipped: Vec<String> = read("steps.json")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter(|st| {
                    str_of(st, "status") == "skipped" && !str_of(st, "note").starts_with("no rules")
                })
                .map(|st| str_of(st, "step").to_owned())
                .collect();
            if !skipped.is_empty() {
                format!(
                    "steps not measured ({}): staying in audit; install the tools and run check.sh ratchet",
                    skipped.join(" ")
                )
            } else if n == 0 {
                cfg.set_mode(Mode::Enforce)?;
                "zero findings in the full gate".to_owned()
            } else {
                format!("{n} findings in the full gate: audit first, then ratchet")
            }
        }
        ModeArg::Auto => "kept existing mode (use --mode to change)".to_owned(),
    };

    let mut d = Doc::default();
    d.kv("setup", "done")
        .kv("root", tilde(&root))
        .kv("mode", cfg.mode.as_str())
        .kv("mode_reason", reason);
    let rows: Vec<Vec<Cell>> = s
        .actions
        .iter()
        .map(|x| {
            vec![
                Cell::from(&x.file),
                Cell::from(x.action),
                Cell::from(&x.note),
            ]
        })
        .collect();
    d.table("actions", &["file", "action", "note"], &rows);
    let mut hints = vec!["Run `.rust-guardrails/check.sh` for the full gate (fmt, clippy, drift, tests, deny, machete)".to_owned()];
    if cfg.mode == Mode::Audit {
        hints.push("Fix one slice at a time (`check.sh findings --lint <lint>`), then run `.rust-guardrails/check.sh ratchet`".to_owned());
    }
    if s.actions.iter().any(|x| x.action == "kept") {
        hints.push("Rows with action kept need a manual merge; the note says what".to_owned());
    }
    d.hints(&hints);
    print!("{}", d.finish());
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{AGENTS_BLOCK, AgentsUpdate, agents_update};

    #[test]
    fn agents_block_appends_refreshes_and_refuses_damage() {
        let AgentsUpdate::New(once, true) = agents_update("# Team\n\nKeep it simple.") else {
            panic!("append")
        };
        assert!(once.starts_with("# Team\n\nKeep it simple.\n\n<!-- rust-guardrails:start -->"));
        assert!(matches!(agents_update(&once), AgentsUpdate::Same));
        let stale = format!(
            "{}\n## After\nkept\n",
            once.replace("Quality gate", "Old gate")
        );
        let AgentsUpdate::New(fresh, false) = agents_update(&stale) else {
            panic!("refresh")
        };
        assert!(fresh.contains(AGENTS_BLOCK) && fresh.ends_with("\n## After\nkept\n"));
        assert!(matches!(
            agents_update("<!-- rust-guardrails:start -->\nold\n"),
            AgentsUpdate::Damaged
        ));
        let reversed = "<!-- rust-guardrails:end -->\nx\n<!-- rust-guardrails:start -->\n";
        assert!(matches!(agents_update(reversed), AgentsUpdate::Damaged));
    }
}
