//! Raw and encoded frame types and encoded sound, exchanged between pipeline
//! layers, and what a user does to the picture.
//!
//! This crate is the contract between layers: capture produces a [`Frame`],
//! the encoder turns it into an [`EncodedFrame`], and the decoder turns that
//! back into a [`Frame`] for the renderer. What the user of a client does to
//! the picture goes the other way, as an [`Input`]. The pointer of the
//! machine that is captured is part of the picture, or comes beside it as
//! [`PointerNews`].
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
mod input;
mod pad;
mod payload;
mod place;
mod pointer;
mod sound;
mod yuv;

// What there is to say of a picture on the card depends on the system.
pub use backend::*;
pub use encoded::{Codec, EncodedFrame};
pub use frame::{CpuBuffer, Frame, FrameBuffer, FrameError, PixelFormat, Size};
pub use input::{Button, Input, Key, Motion, Switch, Wheel};
pub use pad::{Pad, PadButton, PadButtons, PadSlot, Rumble, Stick};
pub use payload::Payload;
pub use place::Place;
pub use pointer::{PointerNews, PointerShape, UntoldPointer};
pub use sound::EncodedSound;
pub use yuv::Yuv420Buffer;
