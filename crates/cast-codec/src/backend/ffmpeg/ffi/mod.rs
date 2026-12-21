//! The calls into FFmpeg, behind types that keep its rules.
//!
//! Everything FFmpeg hands out is owned by one of the types here and freed
//! when it is dropped. Nothing outside this module is unsafe.

#![allow(
    unsafe_code,
    reason = "every function in this module is a call into FFmpeg's C interface"
)]

#[cfg(target_os = "linux")]
mod card;
#[cfg(target_os = "windows")]
mod d3d11;
mod decode;
mod encode;
#[cfg(not(target_os = "linux"))]
mod no_card;
#[cfg(not(target_os = "windows"))]
mod no_gpu;

use std::ffi::{CStr, c_char, c_int};
use std::fmt;
use std::ptr::NonNull;

use ffmpeg_sys_next as av;

#[cfg(target_os = "windows")]
use self::d3d11 as gpu;
pub(super) use self::decode::{Decoded, Decoder, Stream};
#[cfg(not(target_os = "linux"))]
use self::no_card as card;

pub(in crate::backend) use self::card::CardDevice;
pub(super) use self::card::CardPicture;
#[cfg(all(test, target_os = "linux"))]
pub(super) use self::card::uploaded;
pub(super) use self::encode::{Config, Encoder, Input, Layout, Packet, Picture};
#[cfg(not(target_os = "windows"))]
use self::no_gpu as gpu;

// What FFmpeg needs of Windows and, linked into the program as it is
// there, does not ask for itself: the names of the Media Foundation
// interfaces that its encoders for that system are written against.
#[cfg(target_os = "windows")]
#[link(name = "mfuuid")]
#[link(name = "strmiids")]
unsafe extern "C" {}

/// A call into FFmpeg that failed.
#[derive(Debug)]
pub(crate) struct Error {
    /// What was being done.
    doing: &'static str,
    /// FFmpeg's code for what went wrong.
    code: c_int,
}

impl Error {
    /// What FFmpeg has to say about the code.
    fn reason(&self) -> String {
        let mut text: [c_char; av::AV_ERROR_MAX_STRING_SIZE] = [0; av::AV_ERROR_MAX_STRING_SIZE];
        // SAFETY: the buffer is writable for the length given with it, and
        // FFmpeg ends what it writes there with a zero.
        let described = unsafe { av::av_strerror(self.code, text.as_mut_ptr(), text.len()) };
        if described < 0 {
            return format!("error {}", self.code);
        }
        // SAFETY: `av_strerror` succeeded, so the buffer holds a string that
        // ends within it.
        let text = unsafe { CStr::from_ptr(text.as_ptr()) };
        text.to_string_lossy().into_owned()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {}", self.doing, self.reason())
    }
}

impl std::error::Error for Error {}

/// Turns a return value of FFmpeg's into a result.
fn check(doing: &'static str, code: c_int) -> Result<c_int, Error> {
    if code < 0 {
        Err(Error { doing, code })
    } else {
        Ok(code)
    }
}

/// What FFmpeg returns when it has no memory left for what it was asked.
fn out_of_memory<T>(doing: &'static str, made: *mut T) -> Result<NonNull<T>, Error> {
    NonNull::new(made).ok_or(Error {
        doing,
        code: av::AVERROR(av::ENOMEM),
    })
}

/// Converts a number to the type FFmpeg wants it in. One that does not fit
/// is one FFmpeg could not work with either.
fn fitting<T: TryFrom<u32>>(doing: &'static str, value: u32) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error {
        doing,
        code: av::AVERROR(av::EINVAL),
    })
}

/// Keeps FFmpeg from writing on the terminal of the process, past its log.
/// What matters of what it has to say comes back as an error.
fn silence() {
    // SAFETY: sets a number that FFmpeg reads, and nothing else.
    unsafe { av::av_log_set_level(av::AV_LOG_QUIET) };
}

/// A codec context of FFmpeg's, freed when it is dropped. Freeing it closes
/// the codec.
struct OwnedContext(NonNull<av::AVCodecContext>);

impl OwnedContext {
    /// Allocates a context for `codec`, which FFmpeg has to know.
    fn for_codec(doing: &'static str, codec: *const av::AVCodec) -> Result<Self, Error> {
        // SAFETY: allocates for a codec the caller got from FFmpeg, and
        // returns null when it cannot.
        let context = unsafe { av::avcodec_alloc_context3(codec) };
        out_of_memory(doing, context).map(Self)
    }
}

impl Drop for OwnedContext {
    fn drop(&mut self) {
        let mut context = self.0.as_ptr();
        // SAFETY: the context was allocated by FFmpeg and nothing else
        // holds it.
        unsafe { av::avcodec_free_context(&raw mut context) };
    }
}

/// A frame of FFmpeg's, freed when it is dropped.
struct OwnedFrame(NonNull<av::AVFrame>);

impl OwnedFrame {
    /// Allocates a frame that holds no picture yet.
    fn new(doing: &'static str) -> Result<Self, Error> {
        // SAFETY: allocates, and returns null when it cannot.
        let frame = unsafe { av::av_frame_alloc() };
        out_of_memory(doing, frame).map(Self)
    }
}

impl Drop for OwnedFrame {
    fn drop(&mut self) {
        let mut frame = self.0.as_ptr();
        // SAFETY: the frame was allocated by FFmpeg. Freeing it gives up
        // this reference to its picture, and the picture with the last one.
        unsafe { av::av_frame_free(&raw mut frame) };
    }
}

/// A packet of FFmpeg's, freed when it is dropped.
struct OwnedPacket(NonNull<av::AVPacket>);

impl OwnedPacket {
    /// Allocates a packet that holds nothing yet.
    fn new(doing: &'static str) -> Result<Self, Error> {
        // SAFETY: allocates, and returns null when it cannot.
        let packet = unsafe { av::av_packet_alloc() };
        out_of_memory(doing, packet).map(Self)
    }
}

impl Drop for OwnedPacket {
    fn drop(&mut self) {
        let mut packet = self.0.as_ptr();
        // SAFETY: the packet was allocated by FFmpeg and nothing else
        // holds it.
        unsafe { av::av_packet_free(&raw mut packet) };
    }
}
