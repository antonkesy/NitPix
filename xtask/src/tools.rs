//! Local tools: cargo, cargo-xwin, cargo-nextest, tar, zip.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";

pub fn workspace_root() -> PathBuf {
    // xtask/ sits directly in the workspace root.
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask has a parent directory").to_path_buf()
}

pub fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

/// The target directory cargo uses for this workspace (honours `CARGO_TARGET_DIR` and
/// `build.target-dir`).
pub fn target_dir(workspace: &Path) -> Result<PathBuf> {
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
pub fn xwin_env() -> Result<Vec<(String, String)>> {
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

pub fn require(program: &str, hint: &str) -> Result<()> {
    match Command::new(program).arg("--version").output() {
        Ok(_) => Ok(()),
        Err(_) => bail!("`{program}` not found: {hint}"),
    }
}

pub fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("starting {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed with {status}");
    }
    Ok(())
}

/// DLLs of a prebuilt FFmpeg (`$FFMPEG_DIR/bin/*.dll`), if `FFMPEG_DIR` is set.
pub fn ffmpeg_dlls() -> Result<Vec<PathBuf>> {
    let Some(dir) = std::env::var_os("FFMPEG_DIR") else { return Ok(Vec::new()) };
    let bin = Path::new(&dir).join("bin");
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
