//! The codecs of FFmpeg.
//!
//! FFmpeg is the one interface to the encoders of every graphics card, of
//! which this backend uses those of NVIDIA cards so far, and it brings
//! decoders that need no hardware.

mod ffi;
mod nvenc;
mod software;
#[cfg(test)]
mod testdata;

pub(super) use self::nvenc::{NvencEncoder, usable};
pub(super) use self::software::SoftwareDecoder;
