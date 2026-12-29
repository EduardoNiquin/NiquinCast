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

use super::Until;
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
/// any, through the sender it comes with, stamped by `clock`. No more of it
/// is sent once `until` asks the stream to end, whatever `serve` waits for.
///
/// # Errors
///
/// Returns what `serve` does, or [`SessionError::Thread`] when there is no
/// thread to send the sound on.
pub(super) fn while_sending<T>(
    sound: Option<(HostSound, Box<dyn PromptSender>)>,
    clock: HostClock,
    until: Until<'_>,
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
            .spawn_scoped(threads, || sending.send_until(until, &over))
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
    /// Sends every piece of sound until `until` or `over` asks to end, the
    /// source ends, the connection does or something fails.
    fn send_until(mut self, until: Until<'_>, over: &StopSignal) {
        loop {
            let next = self.next();
            // Looked at after the wait, so that nothing is sent that was
            // heard while the stream was asked to end.
            if over.is_requested() || until.requested().is_some() {
                return;
            }
            match next {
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
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use cast_audio::{AudioError, FRAME_LEN, SILENCE, Sound};
    use cast_transport::TransportError;

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// A source that gives a piece for each of these times, and then is
    /// quiet without an end.
    struct Scripted(Vec<Duration>);

    impl SoundCapturer for Scripted {
        fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError> {
            if self.0.is_empty() {
                thread::sleep(timeout);
                return Ok(Heard::TimedOut);
            }
            Ok(Heard::Sound(Sound {
                pts: self.0.remove(0),
                samples: Box::new([SILENCE; FRAME_LEN]),
            }))
        }
    }

    /// Numbers what it is given and keeps none of it.
    #[derive(Default)]
    struct Numbering(u64);

    impl Encoder for Numbering {
        fn encode(&mut self, sound: &Sound) -> Result<EncodedSound, AudioError> {
            let number = self.0;
            self.0 += 1;
            Ok(EncodedSound {
                number,
                pts: sound.pts,
                data: Vec::new().into(),
            })
        }
    }

    /// Keeps every message, on a connection that never ends.
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<Message>>>);

    impl PromptSender for Kept {
        fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
            self.0
                .lock()
                .unwrap()
                .push(Message::decode(message).unwrap());
            Ok(())
        }
    }

    /// What is sent of sound captured at `times`, by a host whose client may
    /// have asked for the time 300 ms before there was a source. The stream
    /// lasts for 100 ms.
    fn sent(times: Vec<Duration>) -> Vec<(Duration, Option<Duration>)> {
        sent_by_a_stream(times, false)
    }

    /// Like [`sent`], of a stream that may be one that is to end, and whose
    /// client takes those 100 ms to let it.
    fn sent_by_a_stream(
        times: Vec<Duration>,
        is_to_end: bool,
    ) -> Vec<(Duration, Option<Duration>)> {
        let greeted = Instant::now();
        let clock = HostClock::of(greeted + 300 * MS, greeted);
        let kept = Kept::default();
        let sound = HostSound {
            capturer: Box::new(Scripted(times)),
            encoder: Box::<Numbering>::default(),
        };
        let (stop, evicted) = (StopSignal::new(), StopSignal::new());
        let until = Until {
            stop: &stop,
            evicted: &evicted,
        };
        if is_to_end {
            evicted.request();
        }
        while_sending(Some((sound, Box::new(kept.clone()))), clock, until, || {
            thread::sleep(100 * MS);
            Ok(())
        })
        .unwrap();
        let messages = kept.0.lock().unwrap();
        let packets = messages.iter().map(|message| match message {
            Message::Sound(packet) => packet,
            other => panic!("the sound came as {other:?}"),
        });
        packets
            .map(|packet| (packet.sound.pts, packet.before.as_ref().map(|b| b.pts)))
            .collect()
    }

    #[test]
    fn sound_is_stamped_as_its_client_reads_the_clock_and_brings_the_piece_before() {
        // The clock of a capturer varies a little; and after 124 ms comes a
        // pause.
        let sent = sent(vec![100 * MS, 110 * MS, 124 * MS, 500 * MS, 510 * MS]);

        assert_eq!(
            sent,
            [
                (400 * MS, None),
                (410 * MS, Some(400 * MS)),
                (424 * MS, Some(410 * MS)),
                (800 * MS, None),
                (810 * MS, Some(800 * MS)),
            ]
        );
    }

    #[test]
    fn a_stream_whose_source_is_quiet_ends_when_it_is_over() {
        assert_eq!(sent(Vec::new()), []);
    }

    #[test]
    fn a_stream_that_is_to_end_sends_no_sound_while_its_client_is_waited_for() {
        assert_eq!(sent_by_a_stream(vec![100 * MS, 110 * MS], true), []);
    }

    #[test]
    fn a_piece_that_follows_one_that_was_left_out_comes_without_it() {
        let piece = |number, pts| EncodedSound {
            number,
            pts,
            data: Vec::new().into(),
        };

        assert!(leads_to(&piece(7, 100 * MS), &piece(8, 110 * MS)));
        assert!(!leads_to(&piece(7, 100 * MS), &piece(9, 110 * MS)));
    }
}
