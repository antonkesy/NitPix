//! `cargo xtask fetch-ffmpeg`: download the pinned FFmpeg build (D-01).
//!
//! Layout:
//! - `.ffmpeg/host/`: the build for the machine running cargo (Linux or Windows). The workspace's
//!   `.cargo/config.toml` points `FFMPEG_DLL_PATH` / `FFMPEG_INCLUDE_DIR` here.
//! - `.ffmpeg/win64/`: the Windows build, for cross builds from Linux (`--target windows`).
//!
//! Archives are checked against pinned SHA-256 sums with the platform's own tool (`sha256sum`,
//! PowerShell `Get-FileHash`), downloaded with `curl` and unpacked with `tar`, so this needs no
//! extra crates.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::tools::{require, run as run_cmd, workspace_root};

/// Bumped when the unpacked layout changes, so existing `.ffmpeg/` copies are redone.
const LAYOUT: &str = "3";

/// BtbN's month-end autobuilds are kept long-term; dailies disappear after about two weeks.
pub(crate) const RELEASE: &str = "autobuild-2026-10-31-12-59";
pub(crate) const BUILD: &str = "ffmpeg-n8.1.3-27-g8dca1586f4";
pub(crate) const VERSION: &str = "8.1.3";

struct Pin {
    suffix: &'static str,
    sha256: &'static str,
}

const LINUX64: Pin = Pin {
    suffix: "linux64-lgpl-shared-8.1.tar.xz",
    sha256: "493e89a48da02b9a7d217b60f7f60c3c917c9bed73459d8a106e5e987da082ef",
};
const WIN64: Pin = Pin {
    suffix: "win64-lgpl-shared-8.1.zip",
    sha256: "5cef7bc48e513f3cee7c881e8b2999d835541edb1846c3e89443a67f8f8556ab",
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux64,
    Win64,
}

impl Platform {
    pub(crate) const fn host() -> Self {
        if cfg!(windows) { Self::Win64 } else { Self::Linux64 }
    }

    const fn pin(self) -> &'static Pin {
        match self {
            Self::Linux64 => &LINUX64,
            Self::Win64 => &WIN64,
        }
    }
}

/// Where the build for `platform` lives when fetched for `as_host` (host builds go to `host/`).
pub(crate) fn install_dir(platform: Platform, as_host: bool) -> PathBuf {
    let root = workspace_root().join(".ffmpeg");
    match (as_host, platform) {
        (true, _) => root.join("host"),
        (false, Platform::Linux64) => root.join("linux64"),
        (false, Platform::Win64) => root.join("win64"),
    }
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let platform = match args {
        [] => Platform::host(),
        [flag, target] if flag == "--target" && target == "windows" => Platform::Win64,
        [flag, target] if flag == "--target" && target == "linux" => Platform::Linux64,
        _ => bail!("usage: cargo xtask fetch-ffmpeg [--target windows|linux]"),
    };
    let dir = fetch(platform, platform == Platform::host())?;
    println!("FFmpeg {VERSION} ready in {}", dir.display());
    Ok(())
}

/// Downloads and unpacks the build unless the stamp file says it is already there.
pub(crate) fn fetch(platform: Platform, as_host: bool) -> Result<PathBuf> {
    let pin = platform.pin();
    let file = format!("{BUILD}-{}", pin.suffix);
    let dest = install_dir(platform, as_host);
    let stamp = dest.join(".nitpix-ffmpeg");
    let stamp_text = format!("{file} layout {LAYOUT}");
    if std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == stamp_text) {
        return Ok(dest);
    }

    require("curl", "install curl")?;
    require("tar", "install tar")?;
    let downloads = workspace_root().join(".ffmpeg/downloads");
    std::fs::create_dir_all(&downloads)?;
    let archive = downloads.join(&file);
    if !archive.exists() || sha256(&archive)? != pin.sha256 {
        let url = format!("https://github.com/BtbN/FFmpeg-Builds/releases/download/{RELEASE}/{file}");
        println!("==> downloading {url}");
        let partial = archive.with_extension("part");
        run_cmd(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(&url))?;
        std::fs::rename(&partial, &archive)?;
    }
    let actual = sha256(&archive)?;
    if actual != pin.sha256 {
        bail!("checksum mismatch for {file}: expected {}, got {actual}", pin.sha256);
    }

    println!("==> unpacking into {}", dest.display());
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    let unpack = downloads.join("unpack");
    if unpack.exists() {
        std::fs::remove_dir_all(&unpack)?;
    }
    std::fs::create_dir_all(&unpack)?;
    if Path::new(&file).extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) && !cfg!(windows) {
        // GNU tar can't read zip; Windows' tar.exe (bsdtar) can.
        require("unzip", "install unzip")?;
        run_cmd(Command::new("unzip").arg("-q").arg(&archive).arg("-d").arg(&unpack))?;
    } else {
        run_cmd(Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&unpack))?;
    }
    let top = unpack.join(file.trim_end_matches(".tar.xz").trim_end_matches(".zip"));
    std::fs::rename(&top, &dest).with_context(|| format!("moving {} to {}", top.display(), dest.display()))?;
    std::fs::remove_dir_all(&unpack)?;
    if platform == Platform::Win64 {
        short_import_libs(&dest.join("lib"))?;
    }
    std::fs::write(&stamp, stamp_text)?;
    Ok(dest)
}

/// Replaces the build's MinGW-style import libraries with MSVC short import libraries generated
/// from its `.def` files. The linker can only delay-load DLLs through short import libraries
/// (D-02, D-47).
fn short_import_libs(lib: &Path) -> Result<()> {
    require("llvm-lib", "install LLVM (llvm-lib), or use the Nix devShell")?;
    for entry in std::fs::read_dir(lib)? {
        let def = entry?.path();
        if def.extension().is_none_or(|e| e != "def") {
            continue;
        }
        // avcodec-62.def -> avcodec.lib importing from avcodec-62.dll. BtbN's .def files have no
        // LIBRARY line, so add one; without it the import library names no DLL.
        let stem = def.file_stem().and_then(|s| s.to_str()).context("non-UTF-8 .def name")?;
        let name = stem.split_once('-').map_or(stem, |(name, _)| name);
        let named_def = lib.join(format!("{stem}.named.def"));
        std::fs::write(&named_def, format!("LIBRARY {stem}.dll\n{}", std::fs::read_to_string(&def)?))?;
        let out = lib.join(format!("{name}.lib"));
        run_cmd(
            Command::new("llvm-lib")
                .arg("/machine:x64")
                .arg(format!("/def:{}", named_def.display()))
                .arg(format!("/out:{}", out.display())),
        )?;
        std::fs::remove_file(&named_def)?;
    }
    Ok(())
}

pub(crate) fn sha256(path: &Path) -> Result<String> {
    let output = if cfg!(windows) {
        let script = format!(
            "(Get-FileHash -Algorithm SHA256 -LiteralPath {}).Hash",
            crate::remote::ps_quote(&path.display().to_string())
        );
        crate::tools::powershell(&script).output()
    } else {
        Command::new("sha256sum").arg(path).output()
    }
    .context("computing SHA-256")?;
    if !output.status.success() {
        bail!("checksum tool failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let hash = text.split_whitespace().next().context("empty checksum output")?;
    Ok(hash.to_ascii_lowercase())
}
