//! The thread that sends the sound of a host's stream.
//!
//! Sound comes a hundred times a second and is worth nothing late, so it
//! waits for nothing that the pictures do: not for a frame to be encoded,
//! nor for the client to be served, nor for the connection to have room.
//! What goes wrong with it is said once and ends the sound alone.

use std::thread;

use cast_audio::{Encoder, FRAME_TIME, Heard, SoundCapturer};
use cast_core::app;
use cast_frame::EncodedSound;
use cast_proto::{Message, SoundPacket};
use cast_transport::PromptSender;

use super::clock::HostClock;
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal};

/// What a host hears its sound through, and encodes it with.
pub struct HostSound {
    /// The source of the sound. Its timestamps count from the epoch of the
    /// source of the pictures.
    pub capturer: Box<dyn SoundCapturer>,
    /// The encoder.
    pub encoder: Box<dyn Encoder>,
}

impl std::fmt::Debug for HostSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostSound").finish_non_exhaustive()
    }
}

/// Runs `serve` on this thread while another one sends `sound`, if there is
/// any, through the sender it comes with, stamped by `clock`.
///
/// # Errors
///
/// Returns what `serve` does, or [`SessionError::Thread`] when there is no
/// thread to send the sound on.
pub(super) fn while_sending<T>(
    sound: Option<(HostSound, Box<dyn PromptSender>)>,
    clock: HostClock,
    serve: impl FnOnce() -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    let Some((sound, sender)) = sound else {
        return serve();
    };
    let over = StopSignal::new();
    let sending = Sending {
        sound,
        sender,
        clock,
        before: None,
    };
    thread::scope(|threads| {
        thread::Builder::new()
            .name("cast-sound".to_owned())
            .spawn_scoped(threads, || sending.send_until(&over))
            .map_err(SessionError::Thread)?;
        // However serving ends, the scope waits for that thread.
        let _over = RequestOnDrop(&over);
        serve()
    })
}

/// What it takes to send sound.
struct Sending {
    sound: HostSound,
    sender: Box<dyn PromptSender>,
    clock: HostClock,
    /// The piece that was sent last.
    before: Option<EncodedSound>,
}

impl Sending {
    /// Sends every piece of sound until `over` is requested, the source
    /// ends, the connection does or something fails.
    fn send_until(mut self, over: &StopSignal) {
        while !over.is_requested() {
            match self.next() {
                Ok(Some(message)) => {
                    // How the connection ended is for the thread that
                    // streams to find out.
                    if self.sender.send(message.encode()).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(End::OfTheSource) => return,
                Err(End::Failure(error)) => {
                    let error = app::chain(&error);
                    tracing::warn!(error, "the stream goes on without sound");
                    return;
                }
            }
        }
    }

    /// The message with the next piece of sound, if one comes soon.
    fn next(&mut self) -> Result<Option<Message>, End> {
        let sound = match self.sound.capturer.next_sound(StopSignal::CHECK_INTERVAL)? {
            Heard::Sound(sound) => sound,
            Heard::TimedOut => return Ok(None),
            Heard::Ended => return Err(End::OfTheSource),
        };
        let encoded = self.sound.encoder.encode(&sound)?;
        let sound = EncodedSound {
            pts: self.clock.told_of(encoded.pts),
            ..encoded
        };
        let before = self.before.replace(sound.clone());
        Ok(Some(Message::Sound(SoundPacket {
            before: before.filter(|before| leads_to(before, &sound)),
            sound,
        })))
    }
}

/// Whether `sound` goes on where `before` ended. After a pause the client
/// has long played what was before it.
fn leads_to(before: &EncodedSound, sound: &EncodedSound) -> bool {
    let apart = sound.pts.saturating_sub(before.pts);
    before.number.checked_add(1) == Some(sound.number) && apart < FRAME_TIME * 3 / 2
}

/// Why no more sound is sent.
enum End {
    /// The source has none any more.
    OfTheSource,
    Failure(cast_audio::AudioError),
}

impl From<cast_audio::AudioError> for End {
    fn from(error: cast_audio::AudioError) -> Self {
        Self::Failure(error)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn piece(number: u64, millis: u64) -> EncodedSound {
        EncodedSound {
            number,
            pts: Duration::from_millis(millis),
            data: Vec::new().into(),
        }
    }

    #[test]
    fn a_piece_leads_to_the_one_that_goes_on_where_it_ended() {
        let before = piece(7, 100);

        assert!(leads_to(&before, &piece(8, 110)));
        // The clock of a capturer varies a little.
        assert!(leads_to(&before, &piece(8, 114)));
        assert!(!leads_to(&before, &piece(8, 400)), "after a pause");
        assert!(!leads_to(&before, &piece(9, 114)), "one was left out");
    }
}
