//! Hardware encoders, through FFmpeg.
//!
//! FFmpeg is the one interface to the encoders of every graphics card. This
//! backend uses the ones of NVIDIA cards so far.

mod ffi;
mod nvenc;

pub(super) use self::nvenc::{NvencEncoder, usable};
