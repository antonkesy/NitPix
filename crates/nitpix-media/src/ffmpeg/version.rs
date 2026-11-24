//! The FFmpeg libraries this binary was built against and the ones it actually loaded (D-02).

use std::ffi::CStr;

use rsmpeg::ffi;

/// libavcodec major version the bindings were generated for.
pub const BUILD_AVCODEC_MAJOR: u32 = ffi::LIBAVCODEC_VERSION_MAJOR;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedFfmpeg {
    /// FFmpeg's version string, e.g. `n8.1.3-27-g8dca1586f4`.
    pub version: String,
    /// libavcodec version as `major.minor.micro`.
    pub avcodec: (u32, u32, u32),
    /// `./configure` flags of the loaded build.
    pub configuration: String,
}

/// Queries the FFmpeg libraries loaded into this process.
pub fn loaded() -> LoadedFfmpeg {
    // SAFETY: av_version_info, avcodec_version and avcodec_configuration take no arguments and
    // return a static NUL-terminated string or a plain integer.
    let (version, avcodec, configuration) = unsafe {
        (CStr::from_ptr(ffi::av_version_info()), ffi::avcodec_version(), CStr::from_ptr(ffi::avcodec_configuration()))
    };
    LoadedFfmpeg {
        version: version.to_string_lossy().into_owned(),
        avcodec: (avcodec >> 16, (avcodec >> 8) & 0xff, avcodec & 0xff),
        configuration: configuration.to_string_lossy().into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_d02_loaded_major_matches_build() {
        let loaded = loaded();
        println!("{loaded:?}");
        assert_eq!(loaded.avcodec.0, BUILD_AVCODEC_MAJOR);
        assert!(!loaded.version.is_empty());
        // The pinned build is LGPL.
        assert!(!loaded.configuration.contains("--enable-gpl"), "{}", loaded.configuration);
    }
}
