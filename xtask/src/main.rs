//! `cargo xtask`: build and test automation for NitPix.
//!
//! - `win-test`: cross-build the test suite for Windows, run it on the Windows test machine over
//!   SSH and pull the JUnit results back.
//! - `win-deploy`: cross-build a release, zip it and unpack it on the Windows test machine.
//!
//! Both read the machine from `.cargo/xtask.toml` (see `.cargo/xtask.toml.example`).

mod config;
mod remote;
mod tools;
mod win_deploy;
mod win_test;

use anyhow::{Result, bail};

const USAGE: &str = "\
usage: cargo xtask <command> [options]

commands:
  win-test [--software-only] [-- <nextest filters>]
      Cross-build the tests for x86_64-pc-windows-msvc, run them on the Windows
      machine with cargo-nextest and copy junit.xml back. Fails if the remote
      session can only see a software GPU adapter, unless --software-only.
  win-deploy
      Cross-build a release, zip nitpix.exe with its licenses (and FFmpeg DLLs
      when FFMPEG_DIR is set) and unpack it on the Windows machine.
";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let rest: Vec<String> = args.collect();
    match command.as_deref() {
        Some("win-test") => win_test::run(&rest),
        Some("win-deploy") => {
            if !rest.is_empty() {
                bail!("win-deploy takes no arguments\n\n{USAGE}");
            }
            win_deploy::run()
        }
        Some("-h" | "--help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => bail!("unknown command `{other}`\n\n{USAGE}"),
    }
}
