//! The FFmpeg libraries this binary was built against and the ones it actually loaded (D-02).

use std::ffi::CStr;

use rsmpeg::ffi;

/// libavcodec major version the bindings were generated for.
pub const BUILD_AVCODEC_MAJOR: u32 = ffi::LIBAVCODEC_VERSION_MAJOR;

/// The FFmpeg libraries loaded into this process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedFfmpeg {
    /// FFmpeg's version string, e.g. `n8.1.3-27-g8dca1586f4`.
    pub version: String,
    /// libavcodec version as `major.minor.micro`.
    pub avcodec: (u32, u32, u32),
    /// `./configure` flags of the loaded build.
    pub configuration: String,
    /// Every FFmpeg library and its `major.minor.micro`. Querying each one also makes it a
    /// direct dependency of the binary, so the app's runpath finds all of them (D-02, D-44).
    pub libraries: Vec<(&'static str, (u32, u32, u32))>,
}

/// Queries the FFmpeg libraries loaded into this process.
#[must_use]
pub fn loaded() -> LoadedFfmpeg {
    // SAFETY: av_version_info takes no arguments and returns a static NUL-terminated string.
    let version = unsafe { ffi::av_version_info() };
    // SAFETY: as above.
    let version = unsafe { CStr::from_ptr(version) };
    // SAFETY: avcodec_configuration takes no arguments and returns a static NUL-terminated string.
    let configuration = unsafe { ffi::avcodec_configuration() };
    // SAFETY: as above.
    let configuration = unsafe { CStr::from_ptr(configuration) };
    let functions: [(&'static str, unsafe extern "C" fn() -> std::ffi::c_uint); 7] = [
        ("avutil", ffi::avutil_version),
        ("avcodec", ffi::avcodec_version),
        ("avformat", ffi::avformat_version),
        ("avfilter", ffi::avfilter_version),
        ("avdevice", ffi::avdevice_version),
        ("swscale", ffi::swscale_version),
        ("swresample", ffi::swresample_version),
    ];
    // SAFETY: the *_version functions take no arguments and return a plain integer.
    let libraries = functions.map(|(name, version)| (name, unsafe { version() }));
    let avcodec = libraries[1].1;
    LoadedFfmpeg {
        version: version.to_string_lossy().into_owned(),
        avcodec: split(avcodec),
        configuration: configuration.to_string_lossy().into_owned(),
        libraries: libraries.into_iter().map(|(name, v)| (name, split(v))).collect(),
    }
}

/// FFmpeg's `AV_VERSION_INT` layout: major << 16 | minor << 8 | micro.
const fn split(v: u32) -> (u32, u32, u32) {
    (v >> 16, (v >> 8) & 0xff, v & 0xff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_d02_loaded_major_matches_build() {
        let loaded = loaded();
        println!("{loaded:?}");
        assert_eq!(loaded.avcodec.0, BUILD_AVCODEC_MAJOR);
        assert_ne!(loaded.version, "");
        // The pinned build is LGPL.
        assert!(!loaded.configuration.contains("--enable-gpl"), "{}", loaded.configuration);
    }
}
