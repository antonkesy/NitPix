//! Demux, decode, encode (FFmpeg), frame index and image loading.
//!
//! Empty in M0; decoding arrives in M1a. Raw FFmpeg calls will live in the `ffmpeg` module,
//! the only place in this crate allowed to use `unsafe` (D-15).

#![deny(unsafe_code)]
