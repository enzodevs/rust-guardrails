//! Errors, process helpers and paths shared by every command.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::toon::Doc;

/// A failure reported to the caller as TOON `error:` / `help:` with an exit code.
#[derive(Debug)]
pub struct Fail {
    pub error: String,
    pub help: String,
    pub code: u8,
}

impl Fail {
    pub fn new(error: impl Into<String>, help: impl Into<String>) -> Self {
        Self { error: error.into(), help: help.into(), code: 1 }
    }

    pub fn usage(error: impl Into<String>, help: impl Into<String>) -> Self {
        Self { error: error.into(), help: help.into(), code: 2 }
    }

    pub fn print(&self) -> u8 {
        let mut d = Doc::default();
        d.kv("error", self.error.as_str());
        if !self.help.is_empty() {
            d.kv("help", self.help.as_str());
        }
        print!("{}", d.finish());
        self.code
    }
}

pub type Res<T> = Result<T, Fail>;

/// Best-effort operations (cleanup, progress output) whose failure changes nothing.
pub fn best_effort<T, E>(result: Result<T, E>) {
    drop(result);
}

pub fn progress(msg: &str) {
    eprintln!("rust-guardrails: {msg}");
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// Where pinned tools and rust-guardrails builds live.
pub fn guardrails_home() -> PathBuf {
    if let Some(h) = std::env::var_os("RUST_GUARDRAILS_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    home().unwrap_or_else(|| PathBuf::from("/tmp")).join(".local/share/rust-guardrails")
}

/// PATH with this version's pinned tools first (their store directories, so
/// another rust-guardrails version re-pointing `bin/` cannot change them).
pub fn tool_path() -> OsString {
    let home = guardrails_home();
    let mut dirs: Vec<PathBuf> =
        crate::tools::TOOLS.iter().map(|(t, v)| home.join("bin/.store").join(format!("{t}-{v}"))).collect();
    dirs.push(home.join("bin"));
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// `~/x` for paths under the home directory, so reports never print the user name.
pub fn tilde(p: &Path) -> String {
    if let Some(h) = home()
        && let Ok(rest) = p.strip_prefix(&h)
    {
        return format!("~/{}", rest.display());
    }
    p.display().to_string()
}

pub fn which(path_env: &OsString, tool: &str) -> Option<PathBuf> {
    std::env::split_paths(path_env).map(|d| d.join(tool)).find(|p| is_executable(p))
}

pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A command run in `dir` with the pinned tools on PATH.
pub fn cmd(path_env: &OsString, dir: &Path, program: &str) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir).env("PATH", path_env).stdin(Stdio::null());
    c
}

/// Run with stdout to `out` and stderr to `err` (or `out` when None); returns the exit code.
pub fn run_logged(c: &mut Command, out: &Path, err: Option<&Path>) -> io::Result<i32> {
    let o = File::create(out)?;
    let e = match err {
        Some(p) => File::create(p)?,
        None => o.try_clone()?,
    };
    let status = c.stdout(o).stderr(e).status()?;
    Ok(status.code().unwrap_or(-1))
}

/// Run and capture stdout; None when it cannot start or exits non-zero.
pub fn output(c: &mut Command) -> Option<String> {
    let out = c.stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn succeeds(c: &mut Command) -> bool {
    c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The last `n` lines of a log on one line, at most 240 characters.
pub fn tail_note(log: &Path, n: usize) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    truncate(&lines[start..].join(" "), 240)
}

pub fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Replace a file atomically. A symlink is kept (its target is replaced) and so
/// is the file mode; an interrupted write never leaves a truncated file.
pub fn write_through(path: &Path, content: &str) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.rust-guardrails-{}", std::process::id()));
    let perms = fs::metadata(&target).ok().map(|m| m.permissions());
    let result = fs::write(&tmp, content)
        .and_then(|()| perms.map_or(Ok(()), |p| fs::set_permissions(&tmp, p)))
        .and_then(|()| fs::rename(&tmp, &target));
    if result.is_err() {
        best_effort(fs::remove_file(&tmp));
    }
    result
}

/// `new` with the line endings of `original` (CRLF files stay CRLF).
pub fn same_line_endings(original: &str, new: &str) -> String {
    if !original.contains("\r\n") {
        return new.to_owned();
    }
    new.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A private directory removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    /// A new directory only this user can read (mode 0700).
    pub fn new_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::create_dir_all(parent)?;
        for n in 0..1000_u32 {
            let p = parent.join(format!("{prefix}{}-{n}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&p) {
                Ok(()) => return Ok(Self(p)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("no free temp directory name"))
    }
}

/// Remove `<prefix><pid>-<n>` directories left by runs whose process is gone.
pub fn remove_stale(parent: &Path, prefix: &str) {
    let Ok(entries) = fs::read_dir(parent) else { return };
    for e in entries.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(prefix).and_then(|r| r.split('-').next()) else { continue };
        let alive = pid.parse::<u32>().is_ok()
            && Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if !alive {
            best_effort(fs::remove_dir_all(e.path()));
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        best_effort(fs::remove_dir_all(&self.0));
    }
}
