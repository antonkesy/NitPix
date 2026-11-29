//! `cargo xtask lint`: every static check, without building or running the tests (D-99).
//! `cargo xtask ci` runs it first.
//!
//! - **Rust:** `cargo fmt --check`; clippy with `-D warnings` on the workspace, and on
//!   nitpix-core alone (the workspace build always turns its `serde` feature on); rustdoc with
//!   `-D warnings`.
//! - **MSRV:** `cargo check` with the `rust-version` toolchain from `Cargo.toml`. It runs when
//!   rustup has that toolchain; `--msrv` requires it, `--no-msrv` skips it.
//! - **Repository** (`--no-repo-checks` skips them): typos, taplo (TOML formatting and lint),
//!   cargo-shear (unused dependencies), shellcheck on `scripts/`, the justfile's formatting,
//!   actionlint and zizmor on `.github/`. nixfmt, statix and deadnix check `flake.nix` when
//!   they're installed (the Nix devShell has them).

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::tools::{cargo, require, run as run_cmd, workspace_root};

/// What `lint` runs besides the Rust checks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
    pub repo_checks: bool,
    /// `None`: when the toolchain is installed.
    pub msrv: Option<bool>,
}

impl Default for Options {
    fn default() -> Self {
        Self { repo_checks: true, msrv: None }
    }
}

impl Options {
    /// Takes the options `lint` knows from `args`; returns the rest.
    pub(crate) fn parse(args: &[String]) -> (Self, Vec<String>) {
        let mut options = Self::default();
        let mut rest = Vec::new();
        for arg in args {
            match arg.as_str() {
                "--no-repo-checks" => options.repo_checks = false,
                "--msrv" => options.msrv = Some(true),
                "--no-msrv" => options.msrv = Some(false),
                _ => rest.push(arg.clone()),
            }
        }
        (options, rest)
    }
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let (options, rest) = Options::parse(args);
    if let Some(other) = rest.first() {
        bail!("unknown lint option `{other}`");
    }
    crate::tools::check_libclang()?;
    crate::ffmpeg::fetch(crate::ffmpeg::Platform::host(), true)?;
    checks(options)?;
    println!("==> lint passed");
    Ok(())
}

/// Runs the checks; the FFmpeg build and libclang must already be in place.
pub(crate) fn checks(options: Options) -> Result<()> {
    let ws = workspace_root();
    let cargo_step = |name: &str, args: &[&str], envs: &[(&str, &str)]| -> Result<()> {
        println!("==> {name}");
        run_cmd(cargo().current_dir(&ws).args(args).envs(envs.iter().copied()))
    };
    cargo_step("fmt", &["fmt", "--all", "--check"], &[])?;
    cargo_step("clippy", &["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"], &[])?;
    cargo_step(
        "clippy (nitpix-core without features)",
        &["clippy", "-p", "nitpix-core", "--all-targets", "--", "-D", "warnings"],
        &[],
    )?;
    cargo_step(
        "rustdoc",
        &["doc", "--workspace", "--no-deps", "--document-private-items"],
        &[("RUSTDOCFLAGS", "-D warnings")],
    )?;
    msrv(&ws, options.msrv)?;
    if options.repo_checks {
        repo_checks(&ws)?;
    }
    Ok(())
}

/// `cargo check` with the oldest supported toolchain.
fn msrv(ws: &Path, wanted: Option<bool>) -> Result<()> {
    if wanted == Some(false) {
        return Ok(());
    }
    let version = rust_version(ws)?;
    let installed =
        Command::new("rustup").args(["run", &version, "rustc", "--version"]).output().is_ok_and(|o| o.status.success());
    if !installed {
        if wanted == Some(true) {
            bail!("--msrv needs the {version} toolchain (rustup toolchain install {version} --profile minimal)");
        }
        println!("==> MSRV check skipped: rustup has no {version} toolchain");
        return Ok(());
    }
    println!("==> cargo check (Rust {version}, the MSRV)");
    run_cmd(
        Command::new("rustup")
            .current_dir(ws)
            .args(["run", &version, "cargo", "check"])
            .args(["--workspace", "--all-targets"]),
    )
}

/// `workspace.package.rust-version` from the workspace `Cargo.toml`.
fn rust_version(ws: &Path) -> Result<String> {
    let text = std::fs::read_to_string(ws.join("Cargo.toml")).context("reading Cargo.toml")?;
    let manifest: toml::Table = toml::from_str(&text).context("parsing Cargo.toml")?;
    manifest
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("rust-version"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .context("Cargo.toml has no workspace.package.rust-version")
}

fn repo_checks(ws: &Path) -> Result<()> {
    let devshell = "use the Nix devShell";
    let tool = |name: &str, program: &str, args: &[&str]| -> Result<()> {
        println!("==> {name}");
        require(program, &format!("install {program}, {devshell}, or pass --no-repo-checks"))?;
        run_cmd(Command::new(program).current_dir(ws).args(args))
    };
    tool("typos", "typos", &[])?;
    tool("taplo fmt", "taplo", &["fmt", "--check"])?;
    tool("taplo lint", "taplo", &["lint"])?;
    println!("==> cargo shear");
    require("cargo-shear", &format!("install cargo-shear, {devshell}, or pass --no-repo-checks"))?;
    run_cmd(cargo().current_dir(ws).arg("shear"))?;
    let scripts: Vec<String> = std::fs::read_dir(ws.join("scripts"))
        .context("listing scripts/")?
        .filter_map(|e| e.ok().map(|e| format!("scripts/{}", e.file_name().to_string_lossy())))
        .collect();
    let scripts: Vec<&str> = scripts.iter().map(String::as_str).collect();
    tool("shellcheck", "shellcheck", &scripts)?;
    tool("justfile format", "just", &["--fmt", "--check", "--unstable"])?;
    tool("actionlint", "actionlint", &[])?;
    tool("zizmor", "zizmor", &["--offline", ".github"])?;
    // Optional, like the Windows cross-check: GitHub's runners have no Nix tools.
    let nix_tools: [(&str, &[&str]); 3] =
        [("nixfmt", &["--check", "flake.nix"]), ("statix", &["check", "."]), ("deadnix", &["--fail", "flake.nix"])];
    for (program, args) in nix_tools {
        if Command::new(program).arg("--version").output().is_ok() {
            println!("==> {program}");
            run_cmd(Command::new(program).current_dir(ws).args(args))?;
        } else {
            println!("==> {program} skipped: not installed (the Nix devShell has it)");
        }
    }
    Ok(())
}
