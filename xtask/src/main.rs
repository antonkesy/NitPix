//! `cargo xtask`: build and test automation for NitPix.
//!
//! - `ci`: the GitHub CI checks, run locally.
//! - `lint`: the static checks of `ci` alone (formatting, clippy, rustdoc, MSRV, repository).
//! - `fetch-ffmpeg`: download the pinned FFmpeg build into `.ffmpeg/`.
//! - `gen-testdata`: regenerate the test corpus in `testdata/`.
//! - `win-test`: cross-build the test suite for Windows, run it on the Windows test machine over
//!   SSH and pull the JUnit results back.
//! - `win-deploy`: cross-build a release, zip it and unpack it on the Windows test machine.
//!
//! `win-test` and `win-deploy` read the machine from `.cargo/xtask.toml` (see `.cargo/xtask.toml.example`).

#![forbid(unsafe_code)]
#![expect(clippy::print_stdout, clippy::print_stderr, reason = "xtask reports its progress on the terminal")]

mod ci;
mod config;
mod ffmpeg;
mod flip_images;
mod gen_testdata;
mod lint;
mod package;
mod remote;
mod tools;
mod win_deploy;
mod win_test;

use anyhow::{Result, bail};

const USAGE: &str = "\
usage: cargo xtask <command> [options]

commands:
  ci [--no-deny] [--any-adapter] [--coverage] [--windows] [--cross | --no-cross]
     [lint options]
      Run the CI checks locally: lint, build, test (GPU tests on the software
      adapter unless --any-adapter; through cargo-llvm-cov with --coverage,
      writing <target>/llvm-cov/lcov.info) and cargo deny. On Linux, clippy also
      runs for Windows through cargo-xwin when it's installed (--cross requires
      it, --no-cross skips it). --windows also runs win-test.
  lint [--no-repo-checks] [--msrv | --no-msrv]
      The static checks: cargo fmt, clippy -D warnings (workspace, and
      nitpix-core without features), rustdoc -D warnings, cargo check with the
      MSRV toolchain when rustup has it (--msrv requires it), and the repository
      checks: typos, taplo, cargo-shear, shellcheck, the justfile format,
      actionlint, zizmor, and nixfmt/statix/deadnix when installed.
  fetch-ffmpeg [--target windows|linux]
      Download the pinned FFmpeg build (checksum-verified) into .ffmpeg/host,
      or .ffmpeg/win64 for cross builds. Builds find .ffmpeg/host through
      .cargo/config.toml.
  fetch-flip-images
      Download NVIDIA's FLIP sample images (checksum-verified) into .flip/,
      for the FLIP reference test. `ci` fetches them too.
  gen-testdata [--metrics]
      Regenerate testdata/ (Linux): clips encoded with the system ffmpeg
      (needs libx264, libx265, libsvtav1), expected ffprobe output,
      per-frame checksums and metric results from the pinned build.
      --metrics regenerates only the metric pairs.
  package
      Release build and archive for this platform (Linux .tar.gz, Windows .zip)
      with the FFmpeg libraries, licenses and THIRD_PARTY_NOTICES.md (cargo-about).
  release-notes <tag>
      Print the GitHub release notes, built from docs/milestones/.
  win-test [--software-only] [-- <nextest filters>]
      Cross-build the tests for x86_64-pc-windows-msvc, run them on the Windows
      machine with cargo-nextest and copy junit.xml back. Fails if the remote
      session can only see a software GPU adapter, unless --software-only.
  win-deploy
      Cross-build a release, zip nitpix.exe with its licenses (and FFmpeg DLLs
      from .ffmpeg/win64) and unpack it on the Windows machine.
";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let rest: Vec<String> = args.collect();
    match command.as_deref() {
        Some("ci") => ci::run(&rest),
        Some("lint") => lint::run(&rest),
        Some("fetch-ffmpeg") => ffmpeg::run(&rest),
        Some("fetch-flip-images") => flip_images::run(&rest),
        Some("package") => package::run(&rest),
        Some("release-notes") => package::notes(&rest),
        Some("gen-testdata") => gen_testdata::run(&rest),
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
