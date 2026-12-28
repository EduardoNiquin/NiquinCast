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
/// returned is kept. A client that cannot play it shows the stream all the
/// same, and says so.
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
    use cast_audio::{AudioError, FRAME_LEN, FRAME_TIME, Frame, SILENCE, SoundSource};
    use cast_frame::EncodedSound;
    use cast_proto::Message;

    use super::super::report::SoundReport;
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// How far the host's clock is ahead of the client's.
    const AHEAD: Duration = Duration::from_secs(3_600);

    /// Makes the same loud frame of whatever it is given, and of nothing.
    struct Loud;

    impl Decoder for Loud {
        fn decode(&mut self, _data: &[u8], frame: &mut Frame) -> Result<(), AudioError> {
            self.conceal(frame)
        }

        fn conceal(&mut self, frame: &mut Frame) -> Result<(), AudioError> {
            frame.fill([0.5; 2]);
            Ok(())
        }
    }

    /// A client that hears its host over a way that takes no time, by
    /// clocks that the test reads.
    struct Trial {
        start: Instant,
        clocks: ClockSync,
        meter: Meter,
        buffer: Arc<Mutex<JitterBuffer>>,
        hearing: Hearing,
        /// How many pieces of sound the host has made.
        made: u32,
    }

    impl Trial {
        fn new() -> Self {
            let start = Instant::now();
            let mut clocks = ClockSync::starting_at(start);
            let Message::Ping { asked } = clocks.ask(start) else {
                panic!("a client asks with a ping");
            };
            clocks.answered(asked, (AHEAD, AHEAD), start).unwrap();
            let buffer = Arc::new(Mutex::new(JitterBuffer::new(Box::new(Loud))));
            let hearing = Hearing {
                buffer: Arc::clone(&buffer),
                counted: (None, 0),
            };
            Self {
                start,
                clocks,
                meter: Meter::starting_at(start),
                buffer,
                hearing,
                made: 0,
            }
        }

        /// The next piece of sound, and when it arrives: as soon as its last
        /// sample was captured.
        fn piece(&mut self) -> (EncodedSound, Instant) {
            let captured = FRAME_TIME * self.made;
            let sound = EncodedSound {
                number: self.made.into(),
                pts: AHEAD + captured,
                data: vec![0].into(),
            };
            self.made += 1;
            (sound, self.start + captured + FRAME_TIME)
        }

        /// Lets the player take 10 ms of sound at `now`.
        fn play(&mut self, now: Instant) {
            self.buffer.fill(&mut [SILENCE; FRAME_LEN], now);
        }

        /// Plays `seconds` of sound of which those pieces that `loses` names
        /// do not arrive, and reports the last of them.
        fn heard(
            &mut self,
            seconds: u32,
            carried_along: bool,
            loses: impl Fn(u32) -> bool,
        ) -> SoundReport {
            let mut before = None;
            let mut report = None;
            for number in 0..seconds * 100 {
                let (sound, arrives) = self.piece();
                let packet = SoundPacket {
                    sound: sound.clone(),
                    before: before.replace(sound).filter(|_| carried_along),
                };
                if !loses(number) {
                    let Self { clocks, meter, .. } = self;
                    self.hearing.take(packet, arrives, clocks, meter);
                }
                // Four milliseconds after the packet, every time.
                self.play(arrives + 4 * MS);
                report = self.meter.report_if_due(0, arrives).or(report);
            }
            report.unwrap().sound.unwrap()
        }
    }

    #[test]
    fn the_age_of_sound_is_from_its_capture_to_its_turn() {
        let report = Trial::new().heard(60, true, |_| false);

        // The frame itself, a period of the player and what is held on any
        // network.
        let age = 22 * MS;
        assert!(
            report.latency.abs_diff(age) < MS,
            "it was {:?} old",
            report.latency
        );
        assert!(report.guessed.abs() < f64::EPSILON);
    }

    #[test]
    fn sound_that_was_lost_is_played_from_the_packet_after_it() {
        let loses = |number: u32| number.is_multiple_of(25) && number > 0;

        let with = Trial::new().heard(30, true, loses);
        let without = Trial::new().heard(30, false, loses);

        // Four in the last second alone, which is what is counted.
        assert!((without.guessed - 4.0).abs() < 0.5, "{without:?}");
        assert!(with.guessed.abs() < f64::EPSILON, "{with:?}");
    }

    #[test]
    fn sound_that_was_heard_once_is_counted_once() {
        let mut trial = Trial::new();
        trial.heard(3, true, |_| false);

        // The player stands still from here on. The first piece finds that
        // one was taken since the last arrived, and the others none.
        let mut counted = Vec::new();
        for second in 1..=3 {
            let (sound, arrives) = trial.piece();
            let packet = SoundPacket {
                sound,
                before: None,
            };
            let Trial {
                clocks,
                meter,
                hearing,
                ..
            } = &mut trial;
            hearing.take(packet, arrives, clocks, meter);
            let report = meter.report_if_due(0, arrives + Duration::from_secs(second));
            counted.push(report.unwrap().sound.is_some());
        }

        assert_eq!(counted, [true, false, false]);
    }
}
