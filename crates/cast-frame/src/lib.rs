//! Raw and encoded frame types exchanged between pipeline layers.
//!
//! This crate is the contract between layers: capture produces a [`Frame`],
//! the encoder turns it into an [`EncodedFrame`], and the decoder turns that
//! back into a [`Frame`] for the renderer.
//!
//! The enums here are deliberately exhaustive. Adding a buffer kind, pixel
//! format or codec must fail to compile in every place that has to handle it.

mod encoded;
mod frame;
mod yuv;

pub use encoded::{Codec, EncodedFrame};
pub use frame::{CpuBuffer, Frame, FrameBuffer, FrameError, PixelFormat, Size};
pub use yuv::Yuv420Buffer;
