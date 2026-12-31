//! What an encoder is asked for besides its rate: what makes a picture finer
//! or a frame sooner.
//!
//! These are what a trial on a card may change. The table of
//! `tests/quality.rs` says what each is worth, for those here and for some
//! others, and [`Settings::of`] is the one place to put what it finds.

use cast_frame::Codec;

/// How an encoder keeps to its rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    /// To a mean, with a cap on what it takes for a moment.
    Capped,
    /// To the same all the time.
    Constant,
    /// To a mean alone.
    #[cfg(all(test, feature = "ffmpeg"))]
    Mean,
    /// To a mean, in the way that is there for a short delay.
    #[cfg(all(test, feature = "ffmpeg"))]
    ShortDelay,
}

/// What an encoder is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) control: Control,
    /// The finest quantizer it may use. Without one it goes on refining a
    /// picture that does not change (ADR 0021). What is fine enough for such a
    /// picture is [apart](super::fineness::FINE).
    pub(super) floor: u32,
    /// How much it makes of its bits, from 0, the fastest, to 100.
    pub(super) effort: u32,
}

impl Settings {
    /// Those a stream of `codec` is encoded with.
    ///
    /// They were chosen for H.264 on a desktop, by NVENC's (ADR 0058), and not
    /// measured on a card yet (ADR 0082).
    pub(super) const fn of(codec: Codec) -> Self {
        match codec {
            Codec::H264 | Codec::Hevc | Codec::Raw => Self {
                control: Control::Capped,
                floor: 22,
                effort: 0,
            },
        }
    }
}
