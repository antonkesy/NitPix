use std::path::PathBuf;

use thiserror::Error;

/// Errors from opening, demuxing and decoding sources.
#[derive(Debug, Error)]
pub enum Error {
    /// The file couldn't be opened.
    #[error("cannot open {}: {message}", path.display())]
    Open {
        /// The file.
        path: PathBuf,
        /// Why.
        message: String,
    },

    /// The file has no video stream.
    #[error("the file has no video stream")]
    NoVideoStream,

    /// The decoder's output format has no NitPix layout.
    #[error("pixel format {0} is not supported")]
    UnsupportedPixelFormat(String),

    /// Decoding failed.
    #[error("decoding failed: {0}")]
    Decode(String),

    /// Seeking failed.
    #[error("seek failed: {0}")]
    Seek(String),

    /// The source has no such frame.
    #[error("frame {number} is out of range (the source has {count} frames)")]
    FrameOutOfRange {
        /// The frame asked for.
        number: usize,
        /// Number of frames.
        count: usize,
    },

    /// The zero-copy path can't be used for this stream; the source falls back to downloading.
    #[error("zero-copy unavailable: {0}")]
    ZeroCopyUnavailable(String),

    /// A metric filter run through FFmpeg (VMAF, XPSNR) failed.
    #[error("{filter}: {message}")]
    Filter {
        /// The metric.
        filter: &'static str,
        /// Why.
        message: String,
    },

    /// A frame couldn't be built.
    #[error(transparent)]
    Core(#[from] nitpix_core::Error),
}
