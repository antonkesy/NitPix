use thiserror::Error;

/// Result with this crate's [`enum@Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors from building or slicing frames.
#[derive(Debug, Error)]
pub enum Error {
    /// The frame's size, format and planes don't fit together.
    #[error("invalid frame: {0}")]
    InvalidFrame(String),
}
