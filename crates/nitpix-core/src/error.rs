use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("unknown parameter `{0}`")]
    UnknownParam(String),

    #[error("invalid value for parameter `{key}`: {reason}")]
    InvalidParam { key: String, reason: String },

    #[error("invalid frame: {0}")]
    InvalidFrame(String),

    #[error("unsupported: {0}")]
    Unsupported(String),

    #[error("node index {index} out of range (pipeline has {len} nodes)")]
    NodeIndex { index: usize, len: usize },

    #[error("node `{node}` failed: {message}")]
    Node { node: String, message: String },
}
