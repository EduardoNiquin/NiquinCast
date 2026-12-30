//! Screen capture: produces raw frames for the encoder.

pub mod backend;

use std::time::{Duration, Instant};

use cast_frame::{Frame, FrameError, PointerNews, Size};

/// A source of raw frames.
///
/// The timestamp of a frame is the time from the source's
/// [`epoch`](Self::epoch) to the moment the frame was captured, so whoever
/// has the source can tell how old any of its frames is.
pub trait Capturer: Send {
    /// The moment the timestamps of this source's frames count from. It
    /// stays the same for as long as the source lives.
    fn epoch(&self) -> Instant;

    /// Waits up to `timeout` for the next frame.
    ///
    /// A source that follows a screen has nothing to give while the screen
    /// does not change, so a wait can be long. After [`Captured::TimedOut`]
    /// the source is still running and the call can be repeated: no wait is
    /// unbounded, so the caller decides how long a frame is worth waiting
    /// for.
    ///
    /// The pointer is part of the frames of a source that says nothing of
    /// it. One that leaves it out of its frames says from the start what
    /// becomes of it, with [`Captured::Pointer`]: no frame comes because the
    /// pointer has moved.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when the frame cannot be captured.
    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError>;

    /// The part of the desktop this source shows, for whoever is to act on
    /// what they see in its frames.
    ///
    /// None where it shows no part of a desktop, or its system does not say
    /// which, and that is what a source says unless it says otherwise.
    fn region(&self) -> Option<Region> {
        None
    }

    /// What became of the pictures the screen has had since this was last
    /// asked: why fewer frames come than the screen shows pictures.
    ///
    /// None where the source does not know, and that is what a source says
    /// unless it says otherwise.
    fn pictures(&mut self) -> Option<Pictures> {
        None
    }

    /// Gives frames in memory alone from now on, for an encoder that takes
    /// none on the graphics card. A frame on the card that waits is left
    /// out, and so is any that comes before the source has changed over.
    ///
    /// A source that never puts a frame on the card has nothing to do.
    fn keep_to_memory(&mut self) {}
}

/// What became of the pictures a screen had for some time. Those that are not
/// counted as left out came as frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pictures {
    /// How many it had.
    pub shown: u64,
    /// How many of them were left out because the screen has more than a
    /// source gives.
    pub beyond_rate: u64,
    /// How many of them a newer one had replaced by the time anybody asked
    /// for a frame, or were of no use.
    pub missed: u64,
}

/// A part of a desktop, in the units in which the desktop arranges its
/// displays. On Linux a display of twice the scale has half as many of them
/// as pixels; on Windows they are its pixels, whatever its scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Its left edge, from that of the desktop.
    pub x: i32,
    /// Its top edge, from that of the desktop.
    pub y: i32,
    /// How large it is, in the same units.
    pub size: Size,
}

/// What a capturer has for a caller that waited.
#[derive(Debug)]
pub enum Captured {
    /// The next frame of the source.
    Frame(Frame),
    /// What became of the pointer, which is no part of the frames. A frame
    /// may be there already too.
    Pointer(PointerNews),
    /// The source had no new frame in the time allowed.
    TimedOut,
    /// The source has ended. Every later call reports the same.
    Ended,
}

/// Reasons why capture can fail.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// The capturer was configured with values it cannot work with.
    #[error("invalid capture configuration: {0}")]
    InvalidConfig(&'static str),
    /// The captured pixels do not form a valid frame.
    #[error("the captured frame is invalid")]
    Frame(#[from] FrameError),
    /// This build has no way of capturing the screen of this system.
    #[error("this build cannot capture the screen of this system")]
    Unavailable,
    /// The user did not allow the screen to be captured.
    #[error("the screen was not shared: its user said no")]
    Refused,
    /// The graphics card is gone, as when its driver starts anew, and with it
    /// all that was made on it. Another capturer may work.
    #[error("the graphics card that the screen was captured on is gone")]
    CardLost(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The capture backend reported a failure.
    #[error("the capture backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
