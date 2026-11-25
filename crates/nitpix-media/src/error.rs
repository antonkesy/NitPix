use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("cannot open {}: {message}", path.display())]
    Open { path: PathBuf, message: String },

    #[error("the file has no video stream")]
    NoVideoStream,

    #[error("pixel format {0} is not supported")]
    UnsupportedPixelFormat(String),

    #[error("decoding failed: {0}")]
    Decode(String),

    #[error("seek failed: {0}")]
    Seek(String),

    #[error("frame {number} is out of range (the source has {count} frames)")]
    FrameOutOfRange { number: usize, count: usize },

    /// The zero-copy path can't be used for this stream; the source falls back to downloading.
    #[error("zero-copy unavailable: {0}")]
    ZeroCopyUnavailable(String),

    /// A metric filter run through FFmpeg (VMAF, XPSNR) failed.
    #[error("{filter}: {message}")]
    Filter { filter: &'static str, message: String },

    #[error(transparent)]
    Core(#[from] nitpix_core::Error),
}
