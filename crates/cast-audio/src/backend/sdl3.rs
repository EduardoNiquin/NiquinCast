//! The speakers, through SDL3.
//!
//! On Windows SDL plays through WASAPI, shared with other programs and
//! woken by the sound card, and on Linux through PipeWire. It follows the
//! default output of the system when that changes. See ADR 0050 for what it
//! adds to the delay.

use std::time::Instant;

use ::sdl3::audio::{AudioCallback, AudioFormat, AudioSpec, AudioStream, AudioStreamWithCallback};
use ::sdl3::{AudioSubsystem, hint};

use cast_core::ability::{Ability, Way};

use crate::sound::{SAMPLE_RATE, SILENCE, Stereo};
use crate::{AudioError, Player, SoundSource};

/// Samples the system is asked to take at a time: 5.3 ms. Windows gives the
/// period nearest to it that the driver of the sound card has, which is
/// 10 ms on most; PipeWire has periods of powers of two.
const PERIOD: &str = "256";

/// Plays on the default output of the system.
///
/// Like a window, it belongs to the first thread of the program that uses
/// SDL.
pub struct Sdl3Player {
    // Declared before the subsystem, which it needs to end.
    playing: Option<Playing>,
    audio: AudioSubsystem,
}

impl Sdl3Player {
    /// Gets hold of the system's sound.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Backend`] when the system has none, or when
    /// SDL is in use on another thread.
    pub fn open() -> Result<Self, AudioError> {
        // Read when the output is opened. A name for the mixer of the
        // system, and the period.
        hint::set("SDL_APP_NAME", "NiquinCast");
        hint::set("SDL_AUDIO_DEVICE_SAMPLE_FRAMES", PERIOD);
        // A program that is interrupted closes its connection first.
        hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
        let sdl = ::sdl3::init().map_err(backend)?;
        let audio = sdl.audio().map_err(backend)?;
        Ok(Self {
            playing: None,
            audio,
        })
    }
}

/// Whether this machine has an output to play sound on. Nothing is played.
///
/// Like a window, it belongs to the first thread of the program.
#[must_use]
pub fn ability() -> Ability {
    let output = Sdl3Player::open().and_then(|player| {
        let output = player.audio.default_playback_device();
        output.format().map_err(backend)
    });
    Ability {
        what: "play sound".to_owned(),
        ways: vec![Way::tried("SDL3", "on the default output", output)],
    }
}

impl Player for Sdl3Player {
    fn play(&mut self, source: Box<dyn SoundSource>) -> Result<(), AudioError> {
        // The one before ends first, so that no two are heard at once.
        self.playing = None;
        let spec = AudioSpec {
            freq: i32::try_from(SAMPLE_RATE).ok(),
            channels: Some(2),
            format: Some(AudioFormat::f32_sys()),
        };
        let feeder = Feeder {
            source,
            samples: Vec::new(),
        };
        let device = self.audio.default_playback_device();
        let stream = device
            .open_playback_stream_with_callback(&spec, feeder)
            .map(Playing)
            .map_err(backend)?;
        tracing::info!(
            driver = self.audio.current_audio_driver(),
            output = stream.0.device_name(),
            period = device.format().ok().and_then(|(_, period)| period),
            "the sound is played"
        );
        stream.0.resume().map_err(backend)?;
        self.playing = Some(stream);
        Ok(())
    }
}

/// A stream that is played until this is dropped.
struct Playing(AudioStreamWithCallback<Feeder>);

impl Drop for Playing {
    fn drop(&mut self) {
        // The wrapper frees the feeder before it ends the stream, while SDL
        // may still call it. SDL holds a lock for as long as it does, and
        // takes the same one to pause, so once this returns it does not
        // call again. A stream that cannot be paused has no output left
        // that would call.
        let _ = self.0.pause();
    }
}

impl std::fmt::Debug for Sdl3Player {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Sdl3Player")
            .field("playing", &self.playing.is_some())
            .finish_non_exhaustive()
    }
}

/// Hands SDL samples when it asks for them, on the thread it feeds the
/// output with.
struct Feeder {
    source: Box<dyn SoundSource>,
    /// The samples of one call, kept for their memory.
    samples: Vec<Stereo>,
}

impl AudioCallback<f32> for Feeder {
    fn callback(&mut self, stream: &mut AudioStream, requested: i32) {
        // Values of both channels are counted, and less than a pair is
        // never asked for.
        let pairs = usize::try_from(requested).unwrap_or_default().div_ceil(2);
        self.samples.resize(pairs, SILENCE);
        self.source.fill(&mut self.samples, Instant::now());
        // It fails for want of memory alone, and there is nobody to tell:
        // SDL then plays silence.
        let _ = stream.put_data_f32(self.samples.as_flattened());
    }
}

fn backend(error: ::sdl3::Error) -> AudioError {
    AudioError::Backend(Box::new(error))
}
