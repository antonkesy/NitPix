//! `cargo xtask win-test`: run the test suite on the Windows machine.
//!
//! 1. `cargo nextest archive` for x86_64-pc-windows-msvc, with cargo-xwin's environment.
//! 2. Upload the archive, a tarball of the workspace files tests read at runtime (testdata/,
//!    .config/nextest.toml, crate directories) and the pinned FFmpeg DLLs (`.ffmpeg/win64`).
//! 3. Run `cargo-nextest nextest run --archive-file ... --workspace-remap ...` there.
//! 4. Copy junit.xml back to `<target>/xtask/win-test-junit.xml`.
//!
//! Tests that read files must locate them through the `CARGO_MANIFEST_DIR` environment variable
//! at runtime, not `env!` at compile time, so the remapped workspace is used.

use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};

use crate::config;
use crate::remote::{download, powershell, ps_quote, upload};
use crate::tools::{
    WINDOWS_TARGET, cargo, check_libclang, ffmpeg_dlls, require, run as run_cmd, target_dir, windows_ffmpeg,
    windows_ffmpeg_env, workspace_root, xwin_env,
};

const ARCHIVE: &str = "nitpix-win-tests.tar.zst";
const WORKSPACE_TAR: &str = "nitpix-ws.tar.gz";
/// Workspace paths the tests may need at runtime; missing ones are skipped.
const WORKSPACE_PATHS: [&str; 4] = [".config", "Cargo.toml", "crates", "testdata"];

pub(crate) fn run(args: &[String]) -> Result<()> {
    let mut software_only = false;
    let mut filters: &[String] = &[];
    for (i, arg) in args.iter().enumerate() {
        match arg.as_str() {
            "--software-only" => software_only = true,
            "--" => {
                filters = &args[i + 1..];
                break;
            }
            other => bail!("unknown win-test option `{other}`"),
        }
    }

    let ws = workspace_root();
    let config = config::load(&ws)?;
    let win = &config.windows;
    for (tool, hint) in [
        ("ssh", "install an OpenSSH client"),
        ("scp", "install an OpenSSH client"),
        ("tar", "install GNU or BSD tar"),
        ("cargo-nextest", "install cargo-nextest, or use the Nix devShell"),
    ] {
        require(tool, hint)?;
    }

    let out = target_dir(&ws)?.join("xtask");
    std::fs::create_dir_all(&out)?;
    let archive = out.join(ARCHIVE);
    let ws_tar = out.join(WORKSPACE_TAR);

    check_libclang()?;
    let ffmpeg = windows_ffmpeg()?;
    println!("==> building the Windows test archive");
    run_cmd(
        cargo()
            .current_dir(&ws)
            .envs(xwin_env()?)
            .envs(windows_ffmpeg_env(&ffmpeg))
            .args(["nextest", "archive", "--target", WINDOWS_TARGET, "--archive-file"])
            .arg(&archive),
    )?;

    println!("==> packing workspace files");
    let paths: Vec<&str> = WORKSPACE_PATHS.into_iter().filter(|p| ws.join(p).exists()).collect();
    run_cmd(
        Command::new("tar")
            .current_dir(&ws)
            .arg("-czf")
            .arg(&ws_tar)
            .args(["--exclude=target", "--exclude=.git"])
            .args(&paths),
    )?;

    println!("==> uploading to {}:{}", win.destination(), win.test_dir);
    let root = format!("(Join-Path $HOME {})", ps_quote(&win.test_dir));
    powershell(
        win,
        &format!(
            "$ErrorActionPreference = 'Stop'\n\
             $root = {root}\n\
             New-Item -ItemType Directory -Force -Path $root | Out-Null\n\
             Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $root 'bin')\n"
        ),
    )?;
    upload(win, &[archive.as_path(), ws_tar.as_path()], &win.test_dir)?;
    let dlls = ffmpeg_dlls(&ffmpeg)?;
    if !dlls.is_empty() {
        powershell(win, &format!("New-Item -ItemType Directory -Force -Path (Join-Path {root} 'bin') | Out-Null"))?;
        let dll_refs: Vec<&Path> = dlls.iter().map(std::path::PathBuf::as_path).collect();
        upload(win, &dll_refs, &format!("{}/bin", win.test_dir))?;
    }

    println!("==> running tests on {}", win.destination());
    let filter_args: String = filters.iter().flat_map(|f| [" ".to_owned(), ps_quote(f)]).collect();
    let hw_check = if software_only { "" } else { "$env:NITPIX_EXPECT_HW_ADAPTER = '1'\n" };
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         $root = {root}\n\
         Set-Location $root\n\
         Remove-Item -Recurse -Force -ErrorAction SilentlyContinue ws, extract, junit.xml\n\
         New-Item -ItemType Directory ws | Out-Null\n\
         tar -xzf {WORKSPACE_TAR} -C ws\n\
         if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}\n\
         if (Test-Path bin) {{ $env:PATH = (Join-Path $root 'bin') + ';' + $env:PATH }}\n\
         {hw_check}\
         & {nextest} nextest run --archive-file {ARCHIVE} --workspace-remap ws --extract-to extract --extract-overwrite --profile win-test{filter_args}\n\
         $code = $LASTEXITCODE\n\
         $junit = Get-ChildItem -Path extract -Recurse -Filter junit.xml | Select-Object -First 1\n\
         if ($junit) {{ Copy-Item $junit.FullName junit.xml }}\n\
         exit $code\n",
        nextest = ps_quote(&win.nextest),
    );
    let result = powershell(win, &script);

    let junit = out.join("win-test-junit.xml");
    match download(win, &format!("{}/junit.xml", win.test_dir), &junit) {
        Ok(()) => println!("==> JUnit results: {}", junit.display()),
        Err(e) => eprintln!("warning: could not fetch junit.xml: {e:#}"),
    }
    result
}
