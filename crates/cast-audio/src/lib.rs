//! Sound: what a host plays, captured, coded, evened out after its way
//! through the network, and played by whoever watches.
//!
//! On the host a [`SoundCapturer`] gives [`Sound`] and an [`Encoder`] turns
//! it into [`EncodedSound`]. On the client a [`JitterBuffer`] takes that as
//! the network brings it, with a [`Decoder`] of its own, and is the
//! [`SoundSource`] that a [`Player`] plays from.

pub mod backend;
mod buffer;
mod sound;

use std::time::{Duration, Instant};

use cast_frame::EncodedSound;

pub use buffer::{JitterBuffer, Report};
pub use sound::{FRAME_LEN, FRAME_TIME, Frame, SAMPLE_RATE, SILENCE, Sound, Stereo};

/// A source of the sound that a machine plays.
pub trait SoundCapturer: Send {
    /// Waits up to `timeout` for the next piece of sound.
    ///
    /// While nothing plays there is nothing to give, for as long as that
    /// lasts, and the call reports [`Heard::TimedOut`], like a screen that
    /// stands still. A pause is told from pieces that were lost by the next
    /// piece: it follows the one before the pause, and only its timestamp
    /// has moved on. A source gives a moment of silence before it falls
    /// silent, so that whoever plays the sound hears that it ended.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when the sound cannot be captured.
    fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError>;
}

/// What a capturer has for a caller that waited.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// The next piece of sound.
    Sound(Sound),
    /// Nothing was played in the time allowed.
    TimedOut,
    /// The source has ended. Every later call reports the same.
    Ended,
}

/// Compresses sound.
pub trait Encoder: Send {
    /// Compresses `sound`, which follows what was given before, and numbers
    /// what comes out.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when the sound cannot be encoded.
    fn encode(&mut self, sound: &Sound) -> Result<EncodedSound, AudioError>;
}

/// Turns compressed sound back into samples.
pub trait Decoder: Send {
    /// Decodes the bitstream `data` into `frame`.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when `data` is not one frame of sound.
    /// What `frame` holds is then of no meaning.
    fn decode(&mut self, data: &[u8], frame: &mut Frame) -> Result<(), AudioError>;

    /// Fills `frame` with a guess at a frame that did not come, from what
    /// was decoded before it.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when the decoder fails.
    fn conceal(&mut self, frame: &mut Frame) -> Result<(), AudioError>;
}

/// What a player plays from.
pub trait SoundSource: Send {
    /// Fills `out` with the next samples, at the moment `now` at which the
    /// player has to have them.
    ///
    /// It is called on the thread that feeds the sound card, so it never
    /// waits for anything, the network least of all.
    fn fill(&mut self, out: &mut [Stereo], now: Instant);
}

/// Something that plays sound.
///
/// A player is used on the thread that made it and stays there, as a
/// window does.
pub trait Player {
    /// Plays from `source` until the player is dropped, in place of what it
    /// played from before.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when the sound cannot be played.
    fn play(&mut self, source: Box<dyn SoundSource>) -> Result<(), AudioError>;
}

/// Reasons why sound can fail.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// What was to be decoded is not one frame of sound.
    #[error("the encoded sound is not one frame")]
    NotAFrame,
    /// This build has no way of capturing the sound of this system.
    #[error("this build cannot capture the sound of this system")]
    Unavailable,
    /// The audio backend reported a failure.
    #[error("the audio backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
