//! How the app finds the FFmpeg shared libraries at runtime (D-02, D-44).
//!
//! - Linux: runpath to `$ORIGIN/lib` (release layout) and to the build-time FFmpeg lib directory
//!   (development; left out for release archives, `NITPIX_PACKAGE`). It must be `DT_RUNPATH`, not `DT_RPATH`: only `DT_RUNPATH` lets `LD_LIBRARY_PATH`
//!   (set by `loader::prepare` for `NITPIX_FFMPEG_DIR`) take precedence. The app queries every
//!   FFmpeg library's version at startup, so all of them are direct dependencies and `DT_RUNPATH`
//!   reaches them (D-44).
//! - Windows (MSVC): the FFmpeg DLLs are delay-loaded, so `loader::prepare` can point the DLL
//!   search at `<exe dir>\ffmpeg` or `NITPIX_FFMPEG_DIR` before the first FFmpeg call.

/// DLL names of the pinned FFmpeg 8 build (libavcodec 62).
const FFMPEG_DLLS: &[&str] = &[
    "avcodec-62.dll",
    "avdevice-62.dll",
    "avfilter-11.dll",
    "avformat-62.dll",
    "avutil-60.dll",
    "swresample-6.dll",
    "swscale-9.dll",
];

fn main() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DLL_PATH");
    println!("cargo:rerun-if-env-changed=NITPIX_PACKAGE");
    // Release archives (`cargo xtask package`) only look next to the binary.
    let package = std::env::var_os("NITPIX_PACKAGE").is_some();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    match (os.as_str(), env.as_str()) {
        ("linux", _) => {
            let mut rpath = String::from("$ORIGIN/lib");
            if let Ok(dir) = std::env::var("FFMPEG_DLL_PATH")
                && !package
            {
                rpath = format!("{rpath}:{dir}");
            }
            println!("cargo:rustc-link-arg-bins=-Wl,--enable-new-dtags,-rpath,{rpath}");
            // DT_RUNPATH reaches direct dependencies only, so every FFmpeg library must be one.
            // The app's startup version check makes them so; the test harness of the binary
            // doesn't run it, and without this it can't load libavcodec's own libswresample.
            println!("cargo:rustc-link-arg-bins=-Wl,--push-state,--no-as-needed");
            for lib in ["avcodec", "avdevice", "avfilter", "avformat", "avutil", "swresample", "swscale"] {
                println!("cargo:rustc-link-arg-bins=-l{lib}");
            }
            println!("cargo:rustc-link-arg-bins=-Wl,--pop-state");
        }
        ("windows", "msvc") => {
            for dll in FFMPEG_DLLS {
                println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
            }
            println!("cargo:rustc-link-arg-bins=delayimp.lib");
        }
        _ => {}
    }
}
