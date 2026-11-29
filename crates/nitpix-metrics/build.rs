//! Lets this crate's test binaries, which decode through nitpix-media, find the FFmpeg shared
//! libraries at runtime on Linux, without `LD_LIBRARY_PATH`, by adding the build-time FFmpeg lib
//! directory to their rpath.
//!
//! `--disable-new-dtags` emits `DT_RPATH` instead of `DT_RUNPATH`: RUNPATH only covers a binary's
//! direct dependencies, but libswresample etc. are loaded indirectly through libavcodec.

fn main() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DLL_PATH");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && let Ok(dir) = std::env::var("FFMPEG_DLL_PATH")
    {
        println!("cargo:rustc-link-arg=-Wl,--disable-new-dtags,-rpath,{dir}");
    }
}
