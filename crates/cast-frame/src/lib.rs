//! Raw and encoded frame types, and encoded sound, exchanged between pipeline layers.
//!
//! This crate is the contract between layers: capture produces a [`Frame`],
//! the encoder turns it into an [`EncodedFrame`], and the decoder turns that
//! back into a [`Frame`] for the renderer.
//!
//! Sound travels between host and client as [`EncodedSound`].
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
mod sound;
mod yuv;

pub use backend::{GpuDevice, GpuPicture};
pub use encoded::{Codec, EncodedFrame};
pub use frame::{CpuBuffer, Frame, FrameBuffer, FrameError, PixelFormat, Size};
pub use payload::Payload;
pub use place::Place;
pub use sound::EncodedSound;
pub use yuv::Yuv420Buffer;
