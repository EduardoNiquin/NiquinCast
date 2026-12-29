//! What a Windows machine plays, through the loopback of WASAPI.
//!
//! WASAPI lets any program listen to what goes to an output, without a
//! question to its user. This capturer listens to the default one and goes
//! on with another when that becomes the default, when the output changes
//! its format and when it is unplugged. While there is no output that can
//! be listened to, it hears nothing and goes on trying (ADR 0063).
//!
//! # Threads
//!
//! The sound is taken on a thread of this capturer, where everything of
//! WASAPI is made and used. There it is cut into frames, which wait for
//! `next_sound`.

// What needs nothing of Windows is built for the tests of any system. The
// rest is Windows' alone.
mod dating;
mod downmix;
mod follow;

#[cfg(target_os = "windows")]
mod capturer;
#[cfg(target_os = "windows")]
mod client;
#[cfg(target_os = "windows")]
mod failed;
#[cfg(target_os = "windows")]
mod format;
#[cfg(target_os = "windows")]
mod output;
#[cfg(target_os = "windows")]
mod silence;
#[cfg(target_os = "windows")]
mod thread;

#[cfg(target_os = "windows")]
pub(super) use self::capturer::WasapiCapturer;
