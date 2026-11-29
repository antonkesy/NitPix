//! Local tools: cargo, cargo-xwin, cargo-nextest, tar, zip.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub(crate) const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";

pub(crate) fn workspace_root() -> PathBuf {
    // xtask/ sits directly in the workspace root.
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    xtask.parent().unwrap_or(xtask).to_path_buf()
}

/// Windows PowerShell (5.1) for a `-Command` script. Started from PowerShell 7 (as on GitHub's
/// Windows runners) it would inherit 7's `PSModulePath` and fail to load its own modules
/// (`Get-FileHash` "not recognized"), so that variable is cleared.
pub(crate) fn powershell(script: &str) -> Command {
    let mut cmd = Command::new("powershell");
    cmd.env_remove("PSModulePath").args(["-NoProfile", "-NonInteractive", "-Command", script]);
    cmd
}

pub(crate) fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

/// The target directory cargo uses for this workspace (honours `CARGO_TARGET_DIR` and
/// `build.target-dir`).
pub(crate) fn target_dir(workspace: &Path) -> Result<PathBuf> {
    let output = cargo()
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(workspace)
        .output()
        .context("running cargo metadata")?;
    if !output.status.success() {
        bail!("cargo metadata failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).context("parsing cargo metadata")?;
    let dir = metadata["target_directory"].as_str().context("cargo metadata has no target_directory")?;
    Ok(PathBuf::from(dir))
}

/// The environment `cargo xwin` would set to cross-compile for MSVC, so other cargo subcommands
/// (`nextest archive`) can use it too.
pub(crate) fn xwin_env() -> Result<Vec<(String, String)>> {
    let output = cargo()
        .args(["xwin", "env", "--target", WINDOWS_TARGET])
        .output()
        .context("running `cargo xwin env` (install cargo-xwin, or use the Nix devShell)")?;
    if !output.status.success() {
        bail!("cargo xwin env failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    parse_exports(&String::from_utf8_lossy(&output.stdout))
}

/// Parses `export KEY="value";` lines.
fn parse_exports(text: &str) -> Result<Vec<(String, String)>> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("export "))
        .map(|assignment| {
            let (key, value) = assignment
                .split_once('=')
                .with_context(|| format!("unexpected line from cargo xwin env: {assignment}"))?;
            let value = value.trim_end_matches(';');
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect()
}

/// rsmpeg's bindings come from `rusty_ffmpeg` 0.16, whose bindgen 0.71 mis-parses FFmpeg's headers
/// with libclang 22 or newer (D-43). Fails early with a hint instead of opaque rsmpeg errors.
pub(crate) fn check_libclang() -> Result<()> {
    let set = std::env::var("LIBCLANG_PATH").ok();
    let newest = if cfg!(windows) {
        // Windows: clang-sys takes libclang.dll from LIBCLANG_PATH or the LLVM install; the
        // clang.exe next to it tells the version.
        set.as_ref().and_then(|dir| clang_exe_major(Path::new(dir)))
    } else {
        let dirs: Vec<PathBuf> = set.as_ref().map_or_else(
            // Where clang-sys looks, including Debian's /usr/lib/llvm-N/lib.
            || {
                let mut dirs: Vec<PathBuf> =
                    ["/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu"].iter().map(PathBuf::from).collect();
                for parent in ["/usr/lib", "/usr/lib64"] {
                    if let Ok(entries) = std::fs::read_dir(parent) {
                        dirs.extend(
                            entries
                                .filter_map(|e| e.ok().map(|e| e.path()))
                                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("llvm")))
                                .map(|p| p.join("lib")),
                        );
                    }
                }
                dirs
            },
            |dir| vec![dir.into()],
        );
        // The highest libclang in the search dirs is what clang-sys picks.
        dirs.iter()
            .filter_map(|d| std::fs::read_dir(d).ok().map(|entries| (d, entries)))
            .flat_map(|(d, entries)| {
                entries
                    .filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .filter_map(move |name| libclang_major(&name).or_else(|| unversioned_major(d, &name)))
            })
            .max()
    };
    match newest {
        Some(major) if major >= 22 => bail!(
            "libclang {major} found{}, but FFmpeg bindings need libclang 21 or older (D-43).\n\
             Install an older one (Arch: `pacman -S clang21`) and set LIBCLANG_PATH \
             (e.g. /usr/lib/llvm21/lib), use `scripts/with-libclang`, or use the Nix devShell.",
            set.map(|p| format!(" in LIBCLANG_PATH={p}")).unwrap_or_default()
        ),
        _ => Ok(()),
    }
}

/// The major version in a libclang file name: `libclang.so.21.1.8` or Debian's `libclang-18.so.1`.
fn libclang_major(file_name: &str) -> Option<u32> {
    if let Some(rest) = file_name.strip_prefix("libclang.so.") {
        return rest.split('.').next()?.parse().ok();
    }
    file_name.strip_prefix("libclang-")?.split(['.', '-']).next()?.parse().ok()
}

/// An unversioned `libclang.so` in a versioned directory (`/usr/lib/llvm-22/lib`, `llvm21/lib`).
fn unversioned_major(dir: &Path, file_name: &str) -> Option<u32> {
    if file_name != "libclang.so" {
        return None;
    }
    let llvm = dir.parent()?.file_name()?.to_string_lossy().into_owned();
    llvm.strip_prefix("llvm")?.trim_start_matches('-').parse().ok()
}

/// The major version of the `clang.exe` in `dir` (Windows LLVM installs keep libclang.dll there).
fn clang_exe_major(dir: &Path) -> Option<u32> {
    let output = Command::new(dir.join("clang.exe")).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.split("clang version ").nth(1)?;
    version.split('.').next()?.trim().parse().ok()
}

pub(crate) fn require(program: &str, hint: &str) -> Result<()> {
    match Command::new(program).arg("--version").output() {
        Ok(_) => Ok(()),
        Err(_) => bail!("`{program}` not found: {hint}"),
    }
}

pub(crate) fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("starting {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed with {status}");
    }
    Ok(())
}

/// The pinned Windows FFmpeg build: fetched if needed. Returns its directory.
pub(crate) fn windows_ffmpeg() -> Result<PathBuf> {
    crate::ffmpeg::fetch(crate::ffmpeg::Platform::Win64, cfg!(windows))
}

/// Environment for building against the Windows FFmpeg build in `dir` (overrides the host build
/// set in `.cargo/config.toml`).
pub(crate) fn windows_ffmpeg_env(dir: &Path) -> Vec<(String, String)> {
    vec![
        ("FFMPEG_DLL_PATH".into(), dir.join("lib").display().to_string()),
        ("FFMPEG_INCLUDE_DIR".into(), dir.join("include").display().to_string()),
    ]
}

/// The FFmpeg DLLs in `dir/bin`.
pub(crate) fn ffmpeg_dlls(dir: &Path) -> Result<Vec<PathBuf>> {
    let bin = dir.join("bin");
    let mut dlls: Vec<PathBuf> = std::fs::read_dir(&bin)
        .with_context(|| format!("reading {}", bin.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")))
        .collect();
    dlls.sort();
    Ok(dlls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libclang_major_from_file_name() {
        assert_eq!(libclang_major("libclang.so.22.1.8"), Some(22));
        assert_eq!(libclang_major("libclang.so.21"), Some(21));
        assert_eq!(libclang_major("libclang.so"), None);
        assert_eq!(libclang_major("libclang-cpp.so.22"), None);
        assert_eq!(libclang_major("libclang-18.so.1"), Some(18));
        assert_eq!(unversioned_major(Path::new("/usr/lib/llvm-22/lib"), "libclang.so"), Some(22));
        assert_eq!(unversioned_major(Path::new("/usr/lib/llvm21/lib"), "libclang.so"), Some(21));
        assert_eq!(unversioned_major(Path::new("/usr/lib"), "libclang.so"), None);
    }

    #[test]
    fn parses_xwin_exports() {
        let text = "export CC_x86_64_pc_windows_msvc=\"clang-cl\";\n\
                    export RUSTFLAGS=\"\";\n\
                    export LIB=\"/a/b;/c/d\";\n";
        let env = parse_exports(text).unwrap();
        assert_eq!(
            env,
            [
                ("CC_x86_64_pc_windows_msvc".to_owned(), "clang-cl".to_owned()),
                ("RUSTFLAGS".to_owned(), String::new()),
                ("LIB".to_owned(), "/a/b;/c/d".to_owned()),
            ]
        );
    }
}
