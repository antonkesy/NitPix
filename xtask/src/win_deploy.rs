//! `cargo xtask win-deploy`: release build, zipped and unpacked on the Windows machine.
//!
//! Zip layout (matches the release zip): `nitpix.exe`, `LICENSE` and `ffmpeg\*.dll` from the
//! pinned build (D-01, D-02).

use std::process::Command;

use anyhow::{Context, Result};

use crate::config;
use crate::remote::{powershell, ps_quote, upload};
use crate::tools::{
    WINDOWS_TARGET, cargo, check_libclang, ffmpeg_dlls, require, run as run_cmd, target_dir, windows_ffmpeg,
    windows_ffmpeg_env, workspace_root, xwin_env,
};

const ZIP: &str = "nitpix-windows-x64.zip";

pub(crate) fn run() -> Result<()> {
    let ws = workspace_root();
    let config = config::load(&ws)?;
    let win = &config.windows;
    require("zip", "install Info-ZIP zip, or use the Nix devShell")?;
    require("ssh", "install an OpenSSH client")?;

    println!("==> building release for {WINDOWS_TARGET}");
    check_libclang()?;
    let ffmpeg = windows_ffmpeg()?;
    run_cmd(cargo().current_dir(&ws).envs(xwin_env()?).envs(windows_ffmpeg_env(&ffmpeg)).args([
        "build",
        "--release",
        "--target",
        WINDOWS_TARGET,
        "-p",
        "nitpix-app",
    ]))?;

    let target = target_dir(&ws)?;
    let out = target.join("xtask");
    let stage = out.join("nitpix-windows-x64");
    if stage.exists() {
        std::fs::remove_dir_all(&stage)?;
    }
    std::fs::create_dir_all(&stage)?;
    let exe = target.join(WINDOWS_TARGET).join("release/nitpix.exe");
    std::fs::copy(&exe, stage.join("nitpix.exe")).with_context(|| format!("copying {}", exe.display()))?;
    std::fs::copy(ws.join("LICENSE"), stage.join("LICENSE")).context("copying LICENSE")?;
    std::fs::copy(ws.join(crate::package::INTER_LICENSE), stage.join("Inter-OFL-1.1.txt"))
        .context("copying the font's license")?;
    let dlls = ffmpeg_dlls(&ffmpeg)?;
    if !dlls.is_empty() {
        let ffmpeg = stage.join("ffmpeg");
        std::fs::create_dir_all(&ffmpeg)?;
        for dll in &dlls {
            std::fs::copy(dll, ffmpeg.join(dll.file_name().context("DLL path has no file name")?))?;
        }
    }

    let zip = out.join(ZIP);
    if zip.exists() {
        std::fs::remove_file(&zip)?;
    }
    run_cmd(Command::new("zip").current_dir(&stage).args(["-r", "-q"]).arg(&zip).arg("."))?;
    println!("==> {}", zip.display());

    println!("==> unpacking on {}:{}", win.destination(), win.deploy_dir);
    upload(win, &[zip.as_path()], ".")?;
    powershell(
        win,
        &format!(
            "$ErrorActionPreference = 'Stop'\n\
             $dest = Join-Path $HOME {deploy}\n\
             Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $dest\n\
             Expand-Archive -Path (Join-Path $HOME {zip}) -DestinationPath $dest\n\
             Remove-Item (Join-Path $HOME {zip})\n\
             Write-Output \"deployed to $dest\"\n",
            deploy = ps_quote(&win.deploy_dir),
            zip = ps_quote(ZIP),
        ),
    )
}
