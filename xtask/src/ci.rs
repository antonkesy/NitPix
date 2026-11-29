//! `cargo xtask ci`: the CI checks, runnable locally. `.github/workflows/ci.yml` runs this same
//! command, so local and GitHub CI can't drift apart.
//!
//! Steps: `cargo xtask lint` (formatting, clippy, rustdoc, the MSRV check and the repository
//! checks, see `lint.rs`), `cargo build`, `cargo test` and `cargo deny check`. GPU tests run
//! strictly on the software adapter (lavapipe / WARP), as on GitHub, unless `--any-adapter` is
//! given. `--coverage` runs the tests through cargo-llvm-cov and writes
//! `<target>/llvm-cov/lcov.info`. `--windows` then runs `win-test` on the Windows machine.
//! `--no-repo-checks`, `--msrv` and `--no-msrv` are passed on to `lint`.
//!
//! On Linux, clippy also runs for `x86_64-pc-windows-msvc` through cargo-xwin, so code that only
//! builds on Linux is caught without a Windows machine. It runs when cargo-xwin is installed (the
//! Nix devShell has it); `--cross` requires it, `--no-cross` skips it.

use anyhow::{Result, bail};

use crate::tools::{
    WINDOWS_TARGET, cargo, check_libclang, require, run as run_cmd, target_dir, windows_ffmpeg, windows_ffmpeg_env,
    workspace_root, xwin_env,
};
use crate::win_test;
use crate::{ffmpeg, lint};

pub(crate) fn run(args: &[String]) -> Result<()> {
    let (lint_options, args) = lint::Options::parse(args);
    let mut deny = true;
    let mut coverage = false;
    let mut any_adapter = false;
    let mut windows = false;
    // None: when cargo-xwin is available.
    let mut cross: Option<bool> = None;
    for arg in &args {
        match arg.as_str() {
            "--no-deny" => deny = false,
            "--coverage" => coverage = true,
            "--any-adapter" => any_adapter = true,
            "--windows" => windows = true,
            "--cross" => cross = Some(true),
            "--no-cross" => cross = Some(false),
            other => bail!("unknown ci option `{other}`"),
        }
    }
    if deny {
        require("cargo-deny", "install cargo-deny, use the Nix devShell, or pass --no-deny")?;
    }
    if coverage {
        require(
            "cargo-llvm-cov",
            "install cargo-llvm-cov (and the llvm-tools-preview component) or use the Nix devShell",
        )?;
    }

    check_libclang()?;
    let ffmpeg_dir = ffmpeg::fetch(ffmpeg::Platform::host(), true)?;
    crate::flip_images::fetch()?;

    let ws = workspace_root();
    let step = |name: &str, args: &[&str]| -> Result<()> {
        println!("==> {name}");
        let mut cmd = cargo();
        cmd.current_dir(&ws).args(args);
        if !any_adapter {
            cmd.env("NITPIX_REQUIRE_SOFTWARE_ADAPTER", "1");
        }
        if cfg!(windows) {
            // Test binaries find the FFmpeg DLLs through PATH (Linux uses rpath, see nitpix-media/build.rs).
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![ffmpeg_dir.join("bin")];
            paths.extend(std::env::split_paths(&path));
            cmd.env("PATH", std::env::join_paths(paths)?);
        }
        run_cmd(&mut cmd)
    };

    lint::checks(lint_options)?;
    step("build", &["build", "--workspace"])?;
    // All test binaries run, so one CI run reports every failure.
    let tested = if coverage {
        step("test (coverage)", &["llvm-cov", "--no-report", "--workspace", "--no-fail-fast"])
    } else {
        step("test", &["test", "--workspace", "--no-fail-fast"])
    };
    if let Err(e) = tested {
        if !any_adapter {
            eprintln!(
                "note: GPU tests need a software adapter (lavapipe: `vulkan-swrast` on Arch, \
                 `mesa-vulkan-drivers` on Debian/Ubuntu, or the Nix devShell). \
                 `--any-adapter` allows the default GPU instead."
            );
        }
        return Err(e);
    }
    if coverage {
        let dir = target_dir(&ws)?.join("llvm-cov");
        // cargo-llvm-cov doesn't create the output's directory.
        std::fs::create_dir_all(&dir)?;
        let lcov = dir.join("lcov.info");
        let lcov = lcov.to_string_lossy();
        step("coverage report", &["llvm-cov", "report", "--lcov", "--output-path", &lcov])?;
        step("coverage summary", &["llvm-cov", "report", "--summary-only"])?;
        println!("==> coverage: {lcov}");
    }
    if deny {
        step("deny", &["deny", "check"])?;
    }
    if !cfg!(windows) {
        let xwin = cargo().args(["xwin", "--version"]).output().is_ok_and(|o| o.status.success());
        match cross {
            Some(true) if !xwin => bail!("--cross needs cargo-xwin (cargo install cargo-xwin, or the Nix devShell)"),
            Some(false) => {}
            _ if !xwin => println!("==> cross-check for Windows skipped: cargo-xwin isn't installed"),
            _ => {
                println!("==> clippy ({WINDOWS_TARGET}, cargo-xwin)");
                let ffmpeg = windows_ffmpeg()?;
                run_cmd(
                    cargo()
                        .current_dir(&ws)
                        .envs(xwin_env()?)
                        .envs(windows_ffmpeg_env(&ffmpeg))
                        .args(["clippy", "--target", WINDOWS_TARGET, "--workspace", "--all-targets"])
                        .args(["--", "-D", "warnings"]),
                )?;
            }
        }
    }
    if windows {
        println!("==> win-test");
        win_test::run(&[])?;
    }
    println!("==> ci passed");
    Ok(())
}
