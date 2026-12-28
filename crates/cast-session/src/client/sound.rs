//! The sound of a stream, from the thread that receives it to the player.
//!
//! The two share a buffer: one puts in it what arrives, as it arrives, and
//! the thread of the player takes from it what is to be heard. What the
//! buffer did is counted when something arrives, on the thread that knows
//! how old it is.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cast_audio::{Decoder, JitterBuffer, Player};
use cast_core::app;
use cast_proto::SoundPacket;

use super::report::Meter;
use crate::clock::ClockSync;

/// What a client plays the sound of its host through.
pub struct ClientSound {
    /// The decoder of what the host sends.
    pub decoder: Box<dyn Decoder>,
    /// The player. It is used on the thread the pipeline runs on, and no
    /// other.
    pub player: Box<dyn Player>,
}

impl std::fmt::Debug for ClientSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSound").finish_non_exhaustive()
    }
}

/// Where the sound that arrives is put.
pub(super) struct Hearing {
    buffer: Arc<Mutex<JitterBuffer>>,
    /// The last frame that was counted, and how many had been guessed then.
    counted: (Option<(Duration, Instant)>, u64),
}

/// Has `sound` play what will arrive, for as long as the player that is
/// returned is kept. A client that cannot play it shows
/// the stream all the same, and says so.
pub(super) fn start(sound: ClientSound) -> Option<(Box<dyn Player>, Hearing)> {
    let ClientSound {
        decoder,
        mut player,
    } = sound;
    let buffer = Arc::new(Mutex::new(JitterBuffer::new(decoder)));
    if let Err(error) = player.play(Box::new(Arc::clone(&buffer))) {
        let error = app::chain(&error);
        tracing::warn!(error, "the stream is shown without sound");
        return None;
    }
    let counted = (None, 0);
    Some((player, Hearing { buffer, counted }))
}

impl Hearing {
    /// Takes the sound in `packet` at `now`, and counts in `meter` what was
    /// heard since the last. `clocks` says how old that was.
    pub(super) fn take(
        &mut self,
        packet: SoundPacket,
        now: Instant,
        clocks: &ClockSync,
        meter: &Meter,
    ) {
        let report = {
            let mut buffer = self.buffer();
            // Both are there from now on, whenever they arrived: what this
            // thread did meanwhile makes sound late as the network does.
            if let Some(before) = packet.before {
                buffer.put(before, now);
            }
            buffer.put(packet.sound, now);
            buffer.report()
        };
        let (taken, guessed) = std::mem::replace(&mut self.counted, (report.taken, report.guessed));
        if report.taken == taken {
            return;
        }
        let age = report
            .taken
            .and_then(|(captured, played)| clocks.age_at(captured, played));
        meter.heard(age, report.guessed - guessed);
    }

    fn buffer(&self) -> MutexGuard<'_, JitterBuffer> {
        // Each change leaves the buffer usable, whatever became of the
        // thread that made it.
        self.buffer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use cast_audio::backend::raw::{RawDecoder, RawEncoder};
    use cast_audio::backend::synthetic::tone;
    use cast_audio::{Encoder, FRAME_LEN, FRAME_TIME, SILENCE, Sound, SoundSource};
    use cast_frame::EncodedSound;
    use cast_proto::Message;

    use super::*;
    use crate::clock::StreamClock;

    const MS: Duration = Duration::from_millis(1);

    /// Lets a client hear a tone of `frames` frames, of which those that
    /// `loses` names do not arrive, and returns what was counted.
    fn heard(
        frames: u32,
        carried_along: bool,
        loses: impl Fn(u32) -> bool,
    ) -> super::super::report::SoundReport {
        let start = Instant::now();
        // The host's clock is ahead by an hour, and the way takes nothing.
        let host = StreamClock::counting_from(start).at(start) + Duration::from_secs(3_600);
        let mut clocks = ClockSync::starting_at(start);
        let Message::Ping { asked } = clocks.ask(start) else {
            panic!("a client asks with a ping");
        };
        clocks.answered(asked, (host, host), start).unwrap();

        let mut buffer = Arc::new(Mutex::new(JitterBuffer::new(Box::new(RawDecoder))));
        let mut hearing = Hearing {
            buffer: Arc::clone(&buffer),
            counted: (None, 0),
        };
        let meter = Meter::starting_at(start);
        let mut encoder = RawEncoder::default();
        let mut last: Option<EncodedSound> = None;
        let mut out = [SILENCE; FRAME_LEN];
        for frame in 0..frames {
            let captured = FRAME_TIME * frame;
            let samples = Box::new(tone());
            let pts = host + captured;
            let sound = encoder.encode(&Sound { pts, samples }).unwrap();
            let before = last.replace(sound.clone()).filter(|_| carried_along);
            let arrives = start + captured + FRAME_TIME;
            if !loses(frame) {
                let packet = SoundPacket { sound, before };
                hearing.take(packet, arrives, &clocks, &meter);
            }
            // Four milliseconds after the packet, every time.
            buffer.fill(&mut out, arrives + 4 * MS);
        }
        let end = start + FRAME_TIME * frames;
        meter.report_if_due(0, end).unwrap().sound.unwrap()
    }

    #[test]
    fn the_age_of_sound_is_from_its_capture_to_its_turn() {
        let report = heard(400, true, |_| false);

        // The frame itself, a period of the player and what is held on any
        // network; more until it is known that this one is even.
        let least = 22 * MS;
        assert!(
            (least..least + 20 * MS).contains(&report.latency),
            "it was {:?} old",
            report.latency
        );
        assert!(report.guessed.abs() < f64::EPSILON);
    }

    #[test]
    fn sound_that_was_lost_is_played_from_the_packet_after_it() {
        // One in 50, from when the buffer knows the network on.
        let loses = |frame: u32| frame > 200 && frame.is_multiple_of(50);

        let with = heard(2_000, true, loses);
        let without = heard(2_000, false, loses);

        // Of 36 that were lost a few are guessed, until the buffer has
        // learned how much later the next packet comes.
        assert!(without.guessed * 20.0 > 34.0, "{without:?}");
        assert!(with.guessed * 20.0 < 6.0, "{with:?}");
    }
}
