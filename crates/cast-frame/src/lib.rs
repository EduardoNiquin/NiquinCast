//! Raw and encoded frame types exchanged between pipeline layers.
//!
//! This crate is the contract between layers: capture produces a [`Frame`],
//! the encoder turns it into an [`EncodedFrame`], and the decoder turns that
//! back into a [`Frame`] for the renderer.
//!
//! A frame is held in system memory, or on the graphics card where the
//! system has an interface to it that is supported (see [`GpuPicture`]).
//!
//! The enums here are deliberately exhaustive. Adding a buffer kind, pixel
//! format or codec must fail to compile in every place that has to handle it.

mod backend;
mod encoded;
mod frame;
mod payload;
mod place;
mod yuv;

pub use backend::{GpuDevice, GpuPicture};
pub use encoded::{Codec, EncodedFrame};
pub use frame::{CpuBuffer, Frame, FrameBuffer, FrameError, PixelFormat, Size};
pub use payload::Payload;
pub use place::Place;
pub use yuv::Yuv420Buffer;
