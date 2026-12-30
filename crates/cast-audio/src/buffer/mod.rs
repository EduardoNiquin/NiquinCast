//! The buffer between the network and the player.
//!
//! A sound card takes samples at an even pace, and a network brings them at
//! any. What stands between them has to hold sound for as long as the
//! slowest packet may take, and no longer, because all sound comes that
//! much later. This buffer goes by when packets came of late.
//!
//! It holds packets, not samples, and decodes each when the player needs
//! it: until then a packet may still come, and one that does not is
//! concealed by the decoder.
//!
//! There is no thread and no device here. Whoever has the packet or needs
//! the samples says what time it is.
//!
//! # How sound is held as long as it should be
//!
//! - By playing a little faster or slower than the recording (`speed.rs`),
//!   which also takes out the drift between the clocks of two machines.
//! - At once where nobody hears it: while the sound is quiet, frames are
//!   left out or waited for.
//! - At once where it is broken anyway: when packets were late, what was
//!   guessed in their place is played besides them instead of in their
//!   place, as far as sound is to be held longer.

mod arrivals;
mod packets;
mod resampler;
mod speed;

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cast_frame::EncodedSound;

use self::arrivals::Arrivals;
use self::packets::Packets;
use self::resampler::Resampler;
use self::speed::Speed;
use crate::sound::{FRAME_LEN, FRAME_TIME, Frame, SAMPLE_RATE, SILENCE, Stereo, peak};
use crate::{Decoder, SoundSource};

/// Half a frame, in microseconds: what is off by less is nearest as it is.
const HALF_A_FRAME: i64 = 5_000;

/// A frame, in microseconds.
const A_FRAME: i64 = 10_000;

/// Sound held this much longer than it should be is not played faster,
/// which would take half a minute, but left out: it is what piled up while
/// the player or the machine stood still.
const FAR_TOO_LONG: i64 = 100_000;

/// The most that sound is held beyond what the network calls for because
/// somebody asked. More would be left out at once, and be heard, when they
/// ask for it no longer.
const ASKED_AT_MOST: i64 = FAR_TOO_LONG;

/// The most frames in a row that are guessed: 100 ms, over which the
/// guesses of Opus get ever fainter. After them it makes noise, which is
/// worse than nothing.
const GUESSED_IN_A_ROW: u32 = 10;

/// Sound whose every sample is below this, 80 dB under the loudest, is
/// quiet: nobody hears whether a frame of it is there.
const QUIET: f32 = 1e-4;

/// Samples of silence that are given at a time while nothing plays, a
/// millisecond, after which it is seen again whether something does.
const A_MOMENT: usize = 48;

/// Evens out what the network did to the sound of a stream.
///
/// One buffer serves one stream at a time, whose packets it takes in any
/// order, late, twice or never. It is a [`SoundSource`] for a player, also
/// when shared with the thread that receives the packets, as
/// `Arc<Mutex<_>>`.
///
/// While nothing comes after sound that had fallen quiet it gives silence:
/// that is how a host pauses, not a packet that was lost.
pub struct JitterBuffer {
    decoder: Box<dyn Decoder>,
    arrivals: Arrivals,
    packets: Packets,
    resampler: Resampler,
    speed: Speed,
    /// Whether sound is played. If not, silence is, until there is some
    /// that was held long enough.
    playing: bool,
    /// The number of the packet to play next.
    next: u64,
    /// When the sound of that packet was captured, as far as is known
    /// before it comes.
    pts: Duration,
    /// How many frames before that one were guessed, in a row.
    guessed: u32,
    /// Whether the last frame decoded was quiet.
    quiet: bool,
    /// How much sound the player takes at a time, in microseconds.
    period: i64,
    /// How long sound is to be held at least, in microseconds.
    asked: i64,
    report: Report,
}

/// What a [`JitterBuffer`] did since it was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// Frames that were decoded and played.
    pub played: u64,
    /// Frames that were guessed, because their packet had not come.
    pub guessed: u64,
    /// Packets that came after a guess had been played in their place.
    pub late: u64,
    /// Frames that were left out, for the ones after them to be played
    /// sooner.
    pub skipped: u64,
    /// How long the last frame was held: from when the quickest packet
    /// would have brought it until its turn among the samples the player
    /// takes. What the player does with them comes on top.
    pub held: Duration,
    /// When the sound of that frame was captured, on the clock of the host,
    /// and when it is its turn. None before there was any.
    pub taken: Option<(Duration, Instant)>,
}

impl JitterBuffer {
    /// Makes a buffer for a stream that `decoder` decodes.
    #[must_use]
    pub fn new(decoder: Box<dyn Decoder>) -> Self {
        Self {
            decoder,
            arrivals: Arrivals::new(),
            packets: Packets::default(),
            resampler: Resampler::new(),
            speed: Speed::new(),
            playing: false,
            next: 0,
            pts: Duration::ZERO,
            guessed: 0,
            quiet: true,
            period: 0,
            asked: 0,
            report: Report::default(),
        }
    }

    /// Forgets the stream it served, for another one, whose packets are
    /// numbered and stamped anew. What it did for the one before stays in the
    /// report, and the player goes on.
    pub fn begin_anew(&mut self) {
        self.pause();
        self.arrivals = Arrivals::new();
        self.packets = Packets::default();
        self.next = 0;
        self.pts = Duration::ZERO;
        self.guessed = 0;
        self.asked = 0;
        self.report.taken = None;
    }

    /// Takes a packet that arrived at `arrived`.
    pub fn put(&mut self, packet: EncodedSound, arrived: Instant) {
        if !self.packets.is_new(&packet) {
            return;
        }
        self.arrivals.record(packet.pts, arrived);
        // A guess that was played may still turn out to be one too many.
        if packet.number < self.next.saturating_sub(self.guessed.into()) {
            self.report.late += 1;
        } else {
            self.packets.keep(packet);
        }
    }

    /// Has sound held for `least`, as [`Report::held`] counts it, even if the
    /// network does not call for it: for a picture that comes later than its
    /// sound would. It is brought there unheard, 5 ms each second. Up to
    /// 100 ms more than the network calls for are granted.
    pub fn hold_at_least(&mut self, least: Duration) {
        self.asked = micros(least);
    }

    /// What it did so far.
    #[must_use]
    pub fn report(&self) -> Report {
        self.report
    }

    /// Puts the sound to be played from `at` on into the resampler: a frame,
    /// or a moment of silence when there is none to play yet.
    fn put_more(&mut self, at: Instant) {
        let mut frame = [SILENCE; FRAME_LEN];
        let samples = if self.next_frame(&mut frame, at) {
            &frame[..]
        } else {
            &frame[..A_MOMENT]
        };
        self.resampler.put(samples);
    }

    /// Fills `frame` with the one to play from `at` on, or says that there
    /// is none yet and leaves silence in it.
    fn next_frame(&mut self, frame: &mut Frame, at: Instant) -> bool {
        if self.playing {
            self.take_back_guesses(at);
        } else {
            self.start(at);
        }
        while self.playing {
            // Something is missing that no packet was made of.
            let mut gap = false;
            if let Some(packet) = self.packets.get(self.next) {
                gap = packet.pts > self.pts.saturating_add(FRAME_TIME / 2);
                self.pts = packet.pts;
            }
            let pts = self.pts;
            let excess = self.excess(pts, at);
            if (gap || self.quiet) && excess < -HALF_A_FRAME {
                break;
            }

            let decoded = self
                .packets
                .take(self.next)
                .is_some_and(|packet| self.decoder.decode(&packet.data, frame).is_ok());
            if !decoded {
                if self.quiet || self.guessed == GUESSED_IN_A_ROW {
                    break;
                }
                self.guess(frame);
                self.note(excess, (pts, at));
                return true;
            }

            self.go_on();
            self.guessed = 0;
            self.report.late += self.packets.drop_before(self.next);
            let was_quiet = std::mem::replace(&mut self.quiet, peak(frame) < QUIET);
            let unheard = was_quiet && self.quiet && excess > A_FRAME;
            if (unheard || excess > FAR_TOO_LONG) && self.packets.get(self.next).is_some() {
                self.report.skipped += 1;
                continue;
            }
            self.report.played += 1;
            self.note(excess, (pts, at));
            return true;
        }
        self.pause();
        frame.fill(SILENCE);
        false
    }

    /// Starts to play once the first packet was held long enough.
    fn start(&mut self, at: Instant) {
        while let (Some(first), second) = self.packets.first_two() {
            if self.excess(first.pts, at) < 0 {
                return;
            }
            // Of several that were, the last: the others came too late to
            // be played without delaying all that follow.
            if let Some(second) = second
                && self.excess(second.pts, at) > HALF_A_FRAME
            {
                let second = second.number;
                self.report.skipped += self.packets.drop_before(second);
                continue;
            }
            self.next = first.number;
            self.pts = first.pts;
            self.guessed = 0;
            self.playing = true;
            return;
        }
    }

    fn pause(&mut self) {
        self.playing = false;
        self.quiet = true;
        self.speed = Speed::new();
    }

    /// Goes back to a packet that came after it was guessed, if its sound
    /// is not held for too long yet: the guesses then were a delay.
    fn take_back_guesses(&mut self, at: Instant) {
        for back in (1..=self.guessed).rev() {
            let number = self.next - u64::from(back);
            let in_time = |packet: &EncodedSound| self.excess(packet.pts, at) <= HALF_A_FRAME;
            if self.packets.get(number).is_some_and(in_time) {
                self.next = number;
                self.pts = self.pts.saturating_sub(FRAME_TIME * back);
                self.guessed -= back;
                return;
            }
        }
    }

    fn guess(&mut self, frame: &mut Frame) {
        if self.decoder.conceal(frame).is_err() {
            frame.fill(SILENCE);
        }
        self.go_on();
        self.guessed += 1;
        self.report.guessed += 1;
        if self.guessed == GUESSED_IN_A_ROW {
            fade(frame);
        }
    }

    fn go_on(&mut self) {
        self.next = self.next.saturating_add(1);
        self.pts = self.pts.saturating_add(FRAME_TIME);
    }

    /// Takes note of how long a frame was held that is played now: when it
    /// was captured, and when it is its turn, says `taken`.
    fn note(&mut self, excess: i64, taken: (Duration, Instant)) {
        self.report.taken = Some(taken);
        self.speed.note(excess);
        let held = excess.saturating_add(self.to_be_held());
        self.report.held = Duration::from_micros(held.try_into().unwrap_or_default());
    }

    /// How much longer than it should be the sound captured at `pts` was
    /// held, if it is played from `at` on, in microseconds.
    fn excess(&self, pts: Duration, at: Instant) -> i64 {
        self.arrivals
            .held(pts, at)
            .saturating_sub(self.to_be_held())
    }

    /// How long sound is to be held: what the network calls for, or longer if
    /// somebody asked.
    ///
    /// The network calls for what packets vary by, and a period of the
    /// player on top. The player takes all samples of a period when it
    /// begins, so a packet whose sound is the last of it has to be there
    /// that much before its turn. Which part of a period a packet falls in
    /// moves with the drift between the clocks.
    fn to_be_held(&self) -> i64 {
        let called_for = self.arrivals.hold().saturating_add(self.period);
        let most = called_for.saturating_add(ASKED_AT_MOST);
        self.asked.clamp(called_for, most)
    }
}

impl fmt::Debug for JitterBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JitterBuffer")
            .field("playing", &self.playing)
            .field("next", &self.next)
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl SoundSource for JitterBuffer {
    fn fill(&mut self, out: &mut [Stereo], now: Instant) {
        self.period = micros(time_of(out.len()));
        for (number, sample) in out.iter_mut().enumerate() {
            *sample = loop {
                if let Some(sample) = self.resampler.next(self.speed.get()) {
                    break sample;
                }
                self.put_more(now + time_of(number));
            };
        }
    }
}

impl SoundSource for Arc<Mutex<JitterBuffer>> {
    fn fill(&mut self, out: &mut [Stereo], now: Instant) {
        // Each change leaves the buffer usable, whatever became of the
        // thread that made it.
        let mut buffer = self.lock().unwrap_or_else(PoisonError::into_inner);
        buffer.fill(out, now);
    }
}

/// Lets `frame` end in silence, without a click.
fn fade(frame: &mut Frame) {
    let mut left = 1.0;
    for sample in frame {
        *sample = sample.map(|sample| sample * left);
        left -= 1.0 / 480.0;
    }
}

/// How long `samples` take to play.
fn time_of(samples: usize) -> Duration {
    let samples = u32::try_from(samples).unwrap_or(u32::MAX);
    Duration::from_secs(samples.into()) / SAMPLE_RATE
}

fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
