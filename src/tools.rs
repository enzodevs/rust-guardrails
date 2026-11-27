//! `install-tools`: the pinned tooling from official releases. Every download is
//! verified against a pinned SHA-256 before it is unpacked. No sudo; installed
//! versions are skipped.

use std::fs;
use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::util::{
    TempDir, best_effort, cmd, guardrails_home, is_executable, succeeds, tilde, tool_path, which,
};

const USAGE: &str = "\
rust-guardrails install-tools: install the pinned tooling from official releases.
Every download is verified against a pinned SHA-256 before it is unpacked.

Usage: install-tools.sh [--check]
  --check   report what is installed or missing; install nothing
";

#[derive(Clone, Copy)]
enum Pack {
    Bin,
    Tgz,
    Zip,
}

struct Pin {
    tool: &'static str,
    version: &'static str,
    platform: &'static str,
    pack: Pack,
    sha: &'static str,
    url: &'static str,
}

const fn pin(
    tool: &'static str,
    version: &'static str,
    platform: &'static str,
    pack: Pack,
    sha: &'static str,
    url: &'static str,
) -> Pin {
    Pin {
        tool,
        version,
        platform,
        pack,
        sha,
        url,
    }
}

/// Install order; versions are at least 7 days old when pinned (supply-chain buffer).
const TOOLS: [(&str, &str); 6] = [
    ("lefthook", "2.2.2"),
    ("cargo-deny", "0.22.0"),
    ("cargo-machete", "0.10.1"),
    ("cargo-nextest", "0.9.152"),
    ("ast-grep", "0.51.3"),
    ("cargo-mutants", "27.1.0"),
];

// Prefer static musl builds; ast-grep musl is dynamic, so it uses gnu. A missing
// platform falls back to `cargo install --locked`.
const PINS: &[Pin] = &[
    pin(
        "lefthook",
        "2.2.2",
        "linux-x86_64",
        Pack::Bin,
        "4fbf89eb7748c6aed84d833ee1a29edac48fae614468ca9a82896ec32f2800b6",
        "https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_Linux_x86_64",
    ),
    pin(
        "lefthook",
        "2.2.2",
        "linux-aarch64",
        Pack::Bin,
        "a4d4bf78d902af1a148bf0662af08e13b791061e46e6e2183b0660eed96b43f6",
        "https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_Linux_arm64",
    ),
    pin(
        "lefthook",
        "2.2.2",
        "macos-x86_64",
        Pack::Bin,
        "b02f6ee5e87b54de138ea532dfdb42c4b88400b5f8cfab0900e5155fc81c1713",
        "https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_MacOS_x86_64",
    ),
    pin(
        "lefthook",
        "2.2.2",
        "macos-aarch64",
        Pack::Bin,
        "049c648578c056a180519c4d8c31d5436dbb9df74369b2e29611aae99d7e9b36",
        "https://github.com/evilmartians/lefthook/releases/download/v2.2.2/lefthook_2.2.2_MacOS_arm64",
    ),
    pin(
        "cargo-deny",
        "0.22.0",
        "linux-x86_64",
        Pack::Tgz,
        "98c56e6a408bfa5c3c60744b6015aaa6aa08f743fdeb88386d06fca035bb1786",
        "https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-x86_64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-deny",
        "0.22.0",
        "linux-aarch64",
        Pack::Tgz,
        "4818d44cdcac285776336504fca722493ab634d3377b94a462e98aad3f41484a",
        "https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-aarch64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-deny",
        "0.22.0",
        "macos-aarch64",
        Pack::Tgz,
        "aa23e2f32eaf0b92efb36de3fc925f3e1b841fdafcc555ddab43d4d146cec251",
        "https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.0/cargo-deny-0.22.0-aarch64-apple-darwin.tar.gz",
    ),
    pin(
        "cargo-machete",
        "0.10.1",
        "linux-x86_64",
        Pack::Tgz,
        "785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5",
        "https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-machete",
        "0.10.1",
        "linux-aarch64",
        Pack::Tgz,
        "32271da65eee1b52af60aad7ed34c0466d05b58988fbaeadda510bcef5765282",
        "https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-aarch64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-machete",
        "0.10.1",
        "macos-x86_64",
        Pack::Tgz,
        "19c7384d636a27032ff0b4695b67e79b75a366e5c0573b220bd12bc71b59b435",
        "https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-x86_64-apple-darwin.tar.gz",
    ),
    pin(
        "cargo-machete",
        "0.10.1",
        "macos-aarch64",
        Pack::Tgz,
        "0659860970e26179d730d1a2e99fc6513e41fea122ad5451d7ae43234fc1ebab",
        "https://github.com/bnjbvr/cargo-machete/releases/download/v0.10.1/cargo-machete-v0.10.1-aarch64-apple-darwin.tar.gz",
    ),
    pin(
        "cargo-nextest",
        "0.9.152",
        "linux-x86_64",
        Pack::Tgz,
        "521c5f790ed07ee69d0a88403d9d86a8c8ab27977f12fc73f22aa4e7e14a0f71",
        "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-x86_64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-nextest",
        "0.9.152",
        "linux-aarch64",
        Pack::Tgz,
        "f168dbfe9c9c3a4b247cf10d9c260f3dac90a1373f5c4b1bfd3b0b8ac8d77095",
        "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-aarch64-unknown-linux-musl.tar.gz",
    ),
    pin(
        "cargo-nextest",
        "0.9.152",
        "macos-x86_64",
        Pack::Tgz,
        "2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76",
        "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-universal-apple-darwin.tar.gz",
    ),
    pin(
        "cargo-nextest",
        "0.9.152",
        "macos-aarch64",
        Pack::Tgz,
        "2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76",
        "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-universal-apple-darwin.tar.gz",
    ),
    pin(
        "ast-grep",
        "0.51.3",
        "linux-x86_64",
        Pack::Zip,
        "22803eb0c5bf83164fb7fd76d4721d355ecf0c8466ef47342c1ec7d80897ca47",
        "https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-x86_64-unknown-linux-gnu.zip",
    ),
    pin(
        "ast-grep",
        "0.51.3",
        "linux-aarch64",
        Pack::Zip,
        "5b44fd68e78744934b359b07badce347d4197ed50b341d50f1f99d056ecedb08",
        "https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-aarch64-unknown-linux-gnu.zip",
    ),
    pin(
        "ast-grep",
        "0.51.3",
        "macos-x86_64",
        Pack::Zip,
        "af04ed50179e51316a0139b8bb39502a3841d6c8e9fd9a4bac40987a8c7c3acd",
        "https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-x86_64-apple-darwin.zip",
    ),
    pin(
        "ast-grep",
        "0.51.3",
        "macos-aarch64",
        Pack::Zip,
        "7954eab1e2803d1485f263377be7f359db6d3915312b5d773cd575eb009330b1",
        "https://github.com/ast-grep/ast-grep/releases/download/0.51.3/app-aarch64-apple-darwin.zip",
    ),
    pin(
        "cargo-mutants",
        "27.1.0",
        "linux-x86_64",
        Pack::Tgz,
        "dfe6dc37d0342c891d2829b5a695aa57c2d0edecef7e7d0399a30cc6e206411e",
        "https://github.com/sourcefrog/cargo-mutants/releases/download/v27.1.0/cargo-mutants-x86_64-unknown-linux-gnu.tar.gz",
    ),
    pin(
        "cargo-mutants",
        "27.1.0",
        "macos-x86_64",
        Pack::Tgz,
        "7109a9e9673fe0b977f622e6f32383b6d1cbbf3fbb63b7c30db3267462c74670",
        "https://github.com/sourcefrog/cargo-mutants/releases/download/v27.1.0/cargo-mutants-x86_64-apple-darwin.tar.gz",
    ),
];

pub fn main(args: &[String]) -> u8 {
    let mut check_only = false;
    for a in args {
        match a.as_str() {
            "--check" => check_only = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return 0;
            }
            other => {
                return crate::util::Fail::usage(
                    format!("unknown flag {other}"),
                    "install-tools.sh [--check]",
                )
                .print();
            }
        }
    }
    let mut out = std::io::stdout();
    u8::from(!install(check_only, &mut out))
}

fn platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    Some(format!("{os}-{arch}"))
}

/// The binary runs on this machine. cargo-mutants only answers as a cargo subcommand.
fn runs(bin: &Path) -> bool {
    let mut c = std::process::Command::new(bin);
    if bin.file_name().is_some_and(|n| n == "cargo-mutants") {
        c.arg("mutants");
    }
    succeeds(c.arg("--version"))
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0_u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if e.file_name() == name {
            return Some(p);
        }
    }
    None
}

/// Copy under a temp name, rename, then point bin/<tool> at it: an interrupted
/// install never leaves a stub.
fn place(src: &Path, bin_dir: &Path, tool: &str, version: &str) -> Result<(), String> {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let dest = bin_dir.join(".store").join(format!("{tool}-{version}"));
    let partial = dest.join(format!(".{tool}.partial"));
    let target = dest.join(tool);
    let link = bin_dir.join(tool);
    let tmp_link = bin_dir.join(format!(".{tool}.link"));
    let res = fs::create_dir_all(&dest)
        .and_then(|()| fs::copy(src, &partial))
        .and_then(|_| fs::set_permissions(&partial, fs::Permissions::from_mode(0o755)))
        .and_then(|()| fs::rename(&partial, &target))
        .and_then(|()| {
            best_effort(fs::remove_file(&tmp_link));
            symlink(&target, &tmp_link)
        })
        .and_then(|()| fs::rename(&tmp_link, &link));
    res.map_err(|e| format!("could not install {tool} into {} ({e})", tilde(&dest)))
}

fn from_release(p: &Pin, work: &Path, bin_dir: &Path, log: &mut dyn Write) -> Result<(), String> {
    let tmp = work.join(p.tool);
    let out = tmp.join("out");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let download = tmp.join("download");
    best_effort(writeln!(log, "installing {} {}", p.tool, p.version));
    let path_env = tool_path();
    let fetched = succeeds(
        cmd(&path_env, work, "curl")
            .args(["-fsSL", "--retry", "2", "-o"])
            .arg(&download)
            .arg(p.url),
    );
    if !fetched {
        return Err(format!(
            "download failed for {} {} ({}); check the network and rerun, nothing was installed",
            p.tool, p.version, p.url
        ));
    }
    let actual = sha256(&download).map_err(|e| e.to_string())?;
    if actual != p.sha {
        return Err(format!(
            "checksum mismatch for {} {}: expected {}, got {actual}; nothing was installed, the download may be tampered with or the pin is wrong",
            p.tool, p.version, p.sha
        ));
    }
    let unpacked = match p.pack {
        Pack::Bin => fs::copy(&download, out.join(p.tool)).is_ok(),
        Pack::Tgz => succeeds(
            cmd(&path_env, work, "tar")
                .arg("-xzf")
                .arg(&download)
                .arg("-C")
                .arg(&out),
        ),
        Pack::Zip => succeeds(
            cmd(&path_env, work, "unzip")
                .arg("-q")
                .arg(&download)
                .arg("-d")
                .arg(&out),
        ),
    };
    if !unpacked {
        return Err(format!(
            "could not unpack the {} {} download",
            p.tool, p.version
        ));
    }
    let file = find_file(&out, p.tool).ok_or_else(|| {
        format!(
            "{} binary not found inside the {} {} archive",
            p.tool, p.tool, p.version
        )
    })?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    if !runs(&file) {
        return Err(format!(
            "{} {} does not run on this machine",
            p.tool, p.version
        ));
    }
    place(&file, bin_dir, p.tool, p.version)
}

/// No pinned binary hash here: cargo verifies crate checksums against the crates.io index.
fn from_source(
    tool: &str,
    version: &str,
    work: &Path,
    bin_dir: &Path,
    log: &mut dyn Write,
) -> Result<(), String> {
    let path_env = tool_path();
    if which(&path_env, "cargo").is_none() {
        return Err(format!(
            "no prebuilt {tool} for this platform and cargo is not installed"
        ));
    }
    best_effort(writeln!(
        log,
        "installing {tool} {version} with cargo install --locked (no prebuilt binary for this platform)"
    ));
    let root = work.join(format!("cargo-{tool}"));
    let ok = cmd(&path_env, work, "cargo")
        .args(["install", "--locked", "--quiet", "--root"])
        .arg(&root)
        .arg(format!("{tool}@{version}"))
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(format!("cargo install {tool}@{version} failed"));
    }
    place(&root.join("bin").join(tool), bin_dir, tool, version)
}

fn rustup_components(check_only: bool, log: &mut dyn Write) -> Result<(), String> {
    let path_env = tool_path();
    let here = std::env::temp_dir();
    if which(&path_env, "rustup").is_none() {
        return if which(&path_env, "cargo").is_some() {
            Ok(())
        } else {
            Err("Rust is not installed; install it from https://rustup.rs".to_owned())
        };
    }
    let mut missing = Vec::new();
    if !succeeds(cmd(&path_env, &here, "cargo").args(["clippy", "--version"])) {
        missing.push("clippy");
    }
    if !succeeds(cmd(&path_env, &here, "cargo").args(["fmt", "--version"])) {
        missing.push("rustfmt");
    }
    if missing.is_empty() {
        return Ok(());
    }
    if check_only {
        best_effort(writeln!(
            log,
            "rustup components missing: {}",
            missing.join(" ")
        ));
        return Ok(());
    }
    best_effort(writeln!(
        log,
        "installing rustup components: {}",
        missing.join(" ")
    ));
    let ok = cmd(&path_env, &here, "rustup")
        .args(["component", "add"])
        .args(&missing)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        Ok(())
    } else {
        Err(format!("rustup component add {} failed", missing.join(" ")))
    }
}

/// Install every pinned tool; prints a TOON summary to `out`, progress to stderr.
pub fn install(check_only: bool, out: &mut dyn Write) -> bool {
    use crate::toon::{Cell, Doc};
    let mut err = std::io::stderr();
    let bin_dir = guardrails_home().join("bin");
    let mut d = Doc::default();
    let Some(plat) = platform() else {
        d.kv(
            "error",
            format!(
                "unsupported platform {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        )
        .kv("help", "Linux and macOS on x86_64 or aarch64 only");
        best_effort(write!(out, "{}", d.finish()));
        return false;
    };
    if let Err(e) = fs::create_dir_all(&bin_dir) {
        d.kv("error", format!("cannot create {} ({e})", tilde(&bin_dir)));
        best_effort(write!(out, "{}", d.finish()));
        return false;
    }
    if let Err(e) = rustup_components(check_only, &mut err) {
        d.kv("error", e);
        best_effort(write!(out, "{}", d.finish()));
        return false;
    }
    let Ok(work) = TempDir::new_in(&std::env::temp_dir(), "rust-guardrails-tools.") else {
        d.kv("error", "cannot create a temp directory");
        best_effort(write!(out, "{}", d.finish()));
        return false;
    };
    let (mut new, mut have, mut missing, mut failed) = (0_usize, 0_usize, 0_usize, 0_usize);
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for (tool, version) in TOOLS {
        let installed = bin_dir
            .join(".store")
            .join(format!("{tool}-{version}"))
            .join(tool);
        let status = if is_executable(&installed) && runs(&installed) {
            have += 1;
            "installed"
        } else if check_only {
            missing += 1;
            "missing"
        } else {
            let result = match PINS.iter().find(|p| p.tool == tool && p.platform == plat) {
                Some(p) => from_release(p, &work.0, &bin_dir, &mut err).map(|()| "new"),
                None => from_source(tool, version, &work.0, &bin_dir, &mut err)
                    .map(|()| "new-from-source"),
            };
            match result {
                Ok(s) => {
                    new += 1;
                    s
                }
                Err(e) => {
                    failed += 1;
                    errors.push(format!("{tool}: {e}"));
                    "failed"
                }
            }
        };
        rows.push(vec![
            Cell::from(tool),
            Cell::from(version),
            Cell::from(status),
        ]);
    }
    d.table("tools", &["tool", "version", "status"], &rows)
        .kv("bin", tilde(&bin_dir))
        .kv("new", new)
        .kv("already_installed", have)
        .kv("missing", missing)
        .kv("failed", failed);
    if !errors.is_empty() {
        d.list("errors", &errors);
    }
    if missing > 0 {
        d.hints(&["Run install-tools.sh without --check to install the missing tools".to_owned()]);
    }
    best_effort(write!(out, "{}", d.finish()));
    failed == 0
}

#[cfg(test)]
mod tests {
    use super::{PINS, TOOLS};

    #[test]
    fn pins_are_well_formed_and_match_tool_versions() {
        for p in PINS {
            assert_eq!(p.sha.len(), 64, "{}", p.tool);
            assert!(p.sha.bytes().all(|b| b.is_ascii_hexdigit()), "{}", p.tool);
            assert!(p.url.starts_with("https://github.com/"), "{}", p.url);
            assert!(
                TOOLS.contains(&(p.tool, p.version)),
                "{} {} not in TOOLS",
                p.tool,
                p.version
            );
        }
    }
}
