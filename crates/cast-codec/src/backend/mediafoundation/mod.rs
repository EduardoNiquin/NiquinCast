//! Encoding on any vendor's graphics card, through Media Foundation, the
//! interface Windows has for it (ADR 0058).
//!
//! The driver of a card brings an encoder that Windows finds, a transform
//! that works on its own and says when it takes a picture and when it has a
//! frame. It is asked for the shortest delay: one frame out for every
//! picture in, each depending only on frames before it.
//!
//! What calls Windows is in the files that only Windows builds. What there
//! is to get wrong without it, whose turn it is, which frames can be
//! referred to, what the stream says of itself, is in the others, and is
//! tested everywhere.

#[cfg(target_os = "windows")]
mod call;
#[cfg(target_os = "windows")]
mod device;
#[cfg(target_os = "windows")]
mod encoder;
#[cfg(target_os = "windows")]
mod events;
mod fineness;
#[cfg(target_os = "windows")]
mod library;
mod nv12;
#[cfg(target_os = "windows")]
mod pictures;
#[cfg(target_os = "windows")]
mod prompt;
mod rate;
mod references;
#[cfg(target_os = "windows")]
mod scaler;
mod session;
#[cfg(target_os = "windows")]
mod settings;
mod sizes;
mod stream;
#[cfg(target_os = "windows")]
mod transform;
mod turns;

#[cfg(target_os = "windows")]
pub(crate) use self::device::Device;
#[cfg(target_os = "windows")]
pub(crate) use self::encoder::MediaFoundationEncoder;

#[cfg(test)]
#[cfg(target_os = "windows")]
mod tests;
