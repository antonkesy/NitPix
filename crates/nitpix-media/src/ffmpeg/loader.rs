//! Which FFmpeg libraries the process uses, and "bring your own FFmpeg" (D-02).
//!
//! - Linux: the app finds the bundled libraries through its `DT_RUNPATH`. If `NITPIX_FFMPEG_DIR` is
//!   set, [`prepare`] re-executes the program once with `LD_LIBRARY_PATH` pointing there, which
//!   takes precedence over `DT_RUNPATH` (but would not over `DT_RPATH`, see `nitpix-app/build.rs`).
//! - Windows: the app delay-loads the FFmpeg DLLs (see `nitpix-app/build.rs`). [`prepare`] sets
//!   the DLL directory to `NITPIX_FFMPEG_DIR` or `<exe dir>\ffmpeg` before the first FFmpeg call.
//!
//! [`report`] then says which build was loaded and from where, and whether an override was set
//! but not used (e.g. a different major version, whose library names differ).

use std::path::{Path, PathBuf};

use super::version::{BUILD_AVCODEC_MAJOR, LoadedFfmpeg, loaded};

/// The environment variable naming a directory of FFmpeg libraries to load instead (D-02).
pub const OVERRIDE_ENV: &str = "NITPIX_FFMPEG_DIR";
#[cfg(unix)]
const REEXEC_ENV: &str = "NITPIX_FFMPEG_REEXEC";

/// Applies `NITPIX_FFMPEG_DIR`. Must run first thing in `main`, before any FFmpeg call. On Linux
/// this may replace the process; it only returns an error if that failed.
///
/// # Errors
///
/// The error of re-executing the process with the override's library path (Linux).
pub fn prepare() -> std::io::Result<()> {
    let dir = std::env::var_os(OVERRIDE_ENV).map(PathBuf::from).filter(|d| !d.as_os_str().is_empty());
    platform::prepare(dir.as_deref())
}

/// What was loaded, and from where (D-02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The loaded libraries' versions.
    pub loaded: LoadedFfmpeg,
    /// Where libavcodec was loaded from, if it could be found out.
    pub library: Option<PathBuf>,
    /// `NITPIX_FFMPEG_DIR`, if set.
    pub override_dir: Option<PathBuf>,
}

impl Report {
    /// Whether the loaded libavcodec has the major version this build was compiled against.
    #[must_use]
    pub const fn major_matches(&self) -> bool {
        self.loaded.avcodec.0 == BUILD_AVCODEC_MAJOR
    }

    /// `Some(false)` if an override was set but libavcodec came from somewhere else.
    #[must_use]
    pub fn override_used(&self) -> Option<bool> {
        let dir = self.override_dir.as_ref()?;
        let library = self.library.as_ref()?;
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        Some(library.canonicalize().unwrap_or_else(|_| library.clone()).starts_with(dir))
    }

    /// Logs the report: info for the normal case, warnings for mismatches.
    pub fn log(&self) {
        let library = self.library.as_ref().map_or_else(|| "unknown".into(), |p| p.display().to_string());
        tracing::info!(version = %self.loaded.version, avcodec = ?self.loaded.avcodec, %library, "FFmpeg loaded");
        let libraries: Vec<String> =
            self.loaded.libraries.iter().map(|(n, (a, b, c))| format!("{n} {a}.{b}.{c}")).collect();
        tracing::debug!(libraries = %libraries.join(", "), configuration = %self.loaded.configuration, "FFmpeg details");
        if !self.major_matches() {
            tracing::error!(
                loaded = self.loaded.avcodec.0,
                built_for = BUILD_AVCODEC_MAJOR,
                "loaded libavcodec has a different major version than NitPix was built for"
            );
        }
        if self.override_used() == Some(false) {
            tracing::warn!(
                dir = %self.override_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default(),
                "{OVERRIDE_ENV} is set, but FFmpeg was loaded from elsewhere (is it FFmpeg {}.x?)",
                ffmpeg_major()
            );
        }
    }
}

/// The FFmpeg release major version that ships libavcodec `BUILD_AVCODEC_MAJOR`.
const fn ffmpeg_major() -> u32 {
    // libavcodec 62 is FFmpeg 8; the two have moved in lockstep since FFmpeg 5 (libavcodec 59).
    BUILD_AVCODEC_MAJOR - 54
}

/// Reports the loaded FFmpeg.
pub fn report() -> Report {
    Report {
        loaded: loaded(),
        library: platform::library_path(),
        override_dir: std::env::var_os(OVERRIDE_ENV).map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()),
    }
}

#[cfg(unix)]
mod platform {
    use super::{Path, PathBuf, REEXEC_ENV};

    pub(super) fn prepare(dir: Option<&Path>) -> std::io::Result<()> {
        use std::os::unix::process::CommandExt;

        let Some(dir) = dir else { return Ok(()) };
        if std::env::var_os(REEXEC_ENV).is_some() {
            return Ok(()); // already re-executed with the override
        }
        let mut paths = vec![dir.to_path_buf()];
        if let Some(old) = std::env::var_os("LD_LIBRARY_PATH") {
            paths.extend(std::env::split_paths(&old));
        }
        let library_path = std::env::join_paths(paths).map_err(std::io::Error::other)?;
        // exec only returns on failure.
        Err(std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env("LD_LIBRARY_PATH", library_path)
            .env(REEXEC_ENV, "1")
            .exec())
    }

    /// libavcodec's path from the process's memory map.
    pub(super) fn library_path() -> Option<PathBuf> {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        maps.lines()
            .filter_map(|line| line.split_whitespace().nth(5))
            .find(|path| Path::new(path).file_name().is_some_and(|n| n.to_string_lossy().starts_with("libavcodec.so")))
            .map(PathBuf::from)
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use super::{BUILD_AVCODEC_MAJOR, Path, PathBuf};

    use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, SetDllDirectoryW};
    use windows::core::PCWSTR;

    pub(super) fn prepare(dir: Option<&Path>) -> std::io::Result<()> {
        let dir = match dir {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_exe()?.parent().map(|p| p.join("ffmpeg")).unwrap_or_default(),
        };
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { SetDllDirectoryW(PCWSTR(wide.as_ptr())) }.map_err(std::io::Error::other)
    }

    pub(super) fn library_path() -> Option<PathBuf> {
        let name: Vec<u16> = format!("avcodec-{BUILD_AVCODEC_MAJOR}.dll").encode_utf16().chain(Some(0)).collect();
        // SAFETY: `name` is NUL-terminated; the module handle is only used for the query below.
        let module = unsafe { GetModuleHandleW(PCWSTR(name.as_ptr())) }.ok()?;
        let mut buffer = vec![0u16; 4096];
        // SAFETY: `buffer` is writable for its full length.
        let len = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
        (len > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_d02_report_finds_the_loaded_library() {
        let report = report();
        assert!(report.major_matches());
        if cfg!(target_os = "linux") {
            let library = report.library.expect("libavcodec in /proc/self/maps");
            assert!(library.to_string_lossy().contains("libavcodec.so"), "{}", library.display());
        }
    }

    #[test]
    fn override_detection() {
        let mut report = report();
        report.library = Some(PathBuf::from("/opt/ffmpeg/lib/libavcodec.so.62"));
        report.override_dir = Some(PathBuf::from("/opt/ffmpeg/lib"));
        assert_eq!(report.override_used(), Some(true));
        report.override_dir = Some(PathBuf::from("/elsewhere"));
        assert_eq!(report.override_used(), Some(false));
        report.override_dir = None;
        assert_eq!(report.override_used(), None);
    }

    #[test]
    fn ffmpeg_major_for_libavcodec() {
        assert_eq!(ffmpeg_major(), 8);
    }
}
