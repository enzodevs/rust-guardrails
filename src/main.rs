//! rust-guardrails: quality gates for agent-written Rust. One binary with three
//! commands; projects call it through `.rust-guardrails/check.sh`.

mod check;
mod config;
mod lints;
mod scan;
mod setup;
mod tools;
mod toon;
mod util;

use std::process::ExitCode;

const USAGE: &str = "\
rust-guardrails: quality gates for agent-written Rust.

Usage: rust-guardrails <command> [flags]
  setup          make the Rust project in the current directory agent-ready
  check          the quality gate (projects run .rust-guardrails/check.sh)
  install-tools  install the pinned, checksum-verified tools
  --version      print version
Run a command with --help for its flags.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let code = match args.first().map(String::as_str) {
        Some("setup") => setup::main(rest),
        Some("check") => check::main(rest),
        Some("install-tools") => tools::main(rest),
        Some("-V" | "--version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("-h" | "--help") | None => {
            print!("{USAGE}");
            0
        }
        Some(other) => util::Fail::usage(
            format!("unknown command {other}"),
            "rust-guardrails setup|check|install-tools",
        )
        .print(),
    };
    ExitCode::from(code)
}
