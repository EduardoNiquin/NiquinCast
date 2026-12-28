//! What a host asks of its encoder: rate control.
//!
//! The encoder is told a bitrate and the frames a second it is given, and
//! spends by the frame. The host follows the connection with the first and
//! its source with the second, so that on a link that carries less the
//! frames get smaller instead of fewer, and a source that gives more or
//! fewer frames than it was asked for spends what it is allowed.
//!
//! An encoder may spend more than it is asked for, on a picture that does
//! not get smaller: what it spends on a frame is measured, and the bitrate
//! asked for is what keeps what it really spends to the share of the
//! connection.
//!
//! Every change costs a keyframe where the encoder cannot change its rate
//! otherwise, as NVENC through FFmpeg could not; through its own interface
//! it can (ADR 0036). The bitrate moves in steps, comes down at once when
//! the connection carries less, and goes up a step at a time once the
//! connection has had room for more for a while (ADR 0027, 0039).
//!
//! A client that decodes fewer frames a second than the source gives is
//! sent no more than it said, and the encoder is told so at once: each frame
//! it is sent then gets a larger share of the bitrate (ADR 0035).

use std::collections::VecDeque;
use std::num::{NonZeroU16, NonZeroU32};
use std::time::{Duration, Instant};

use cast_codec::Target;
use cast_frame::Size;

use super::still::STILL_AFTER;

/// The share of what the connection carries that the stream is asked to
/// take, as a fraction. The rest is room for what else travels, for
/// packets sent again, and for the connection to show that it carries
/// more: it only grows while the stream uses half of it or more.
const SHARE: (u64, u64) = (4, 5);

/// The share of what the connection carries above which a stream comes
/// down at once: all of it. Between the two, it stays where it is. The
/// connection's estimate falls by 15% at a time, so that a queue that is
/// gone in a round trip, as one that a keyframe makes, moves nothing; one
/// that is there for two round trips brings the stream down.
const CEILING: (u64, u64) = (1, 1);

/// The bitrates a stream is asked for, as fractions of a power of two:
/// four to a doubling, each about a fifth above the one before.
const STEPS: [(u64, u64); 4] = [
    (1_000, 1_000),
    (1_189, 1_000),
    (1_414, 1_000),
    (1_682, 1_000),
];

/// How long the connection has to have room for a higher bitrate before
/// the stream is asked for it.
const ROOM_FOR: Duration = Duration::from_secs(1);

/// How long a bitrate that the connection could not carry is not asked
/// for again. Below it the stream goes up as it would. Each time it, or
/// one above it, turns out to be too much again within [`REMEMBERED`], it
/// waits twice as long, up to [`LONGEST_RETRY`]: on a link the stream
/// fills, that is how often it finds out whether the link got better.
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LONGEST_RETRY: Duration = Duration::from_secs(16);
const REMEMBERED: Duration = Duration::from_secs(30);

/// Bits a pixel of a frame needs, as a fraction, below which a picture
/// smears: 1/128, about 1 Mbit/s for 1080p at 60 frames a second. The
/// stream is never asked for less; where the connection carries less, the
/// host skips frames instead.
const FLOOR: (u64, u64) = (1, 128);

/// How long the frames given to the encoder are counted over.
const MEASURED_OVER: Duration = Duration::from_secs(1);

/// How far above the frames a second it was told of, as a fraction, a
/// source may go before the encoder is told more. Counts over a second
/// wander by a frame or two.
const FRAME_RATE_SLACK: (u64, u64) = (11, 10);

/// How long a source has to give frames at a lower rate before the encoder
/// is told it.
const SLOWER_FOR: Duration = Duration::from_secs(2);

/// The most frames counted: a second of a screen far faster than any.
const MOST_COUNTED: usize = 1_000;

/// The fewest frames, made since the encoder was last told a rate, by which
/// what it spends is judged. A keyframe is no such frame: the encoder may
/// run ahead of its rate on one, and catches up on those after it.
const FEWEST_JUDGED: usize = 10;

/// What a host asks of its encoder, and when to ask for something else.
#[derive(Debug)]
pub(crate) struct RateControl {
    /// What the encoder was made for: the most the stream may take, and
    /// the frames a second its source was asked for.
    most: Target,
    /// What the encoder is told now.
    current: Target,
    /// When each frame of the last [`MEASURED_OVER`] was given to the
    /// encoder.
    frames: VecDeque<Instant>,
    /// When each frame but a keyframe of the last [`MEASURED_OVER`] was
    /// encoded, and its bits, since the encoder was last told a rate.
    spent: VecDeque<(Instant, u64)>,
    /// The size of the last frame given to the encoder.
    picture: Option<Size>,
    /// Since when the connection has had room for a higher bitrate.
    room_since: Option<Instant>,
    /// Since when the source has given frames at a lower rate.
    slower_since: Option<Instant>,
    /// The last bitrate the connection could not carry.
    too_much: Option<TooMuch>,
}

/// A bitrate the connection could not carry.
#[derive(Debug, Clone, Copy)]
struct TooMuch {
    bitrate: NonZeroU32,
    /// When it came down from it.
    at: Instant,
    /// How long it is not asked for again.
    wait: Duration,
}

/// What the encoder is asked for, and what it was asked for by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    /// What the encoder is told.
    pub(crate) target: Target,
    /// Bits a second the connection said it carries, if it knew.
    pub(crate) carried: Option<u64>,
}

impl RateControl {
    /// Rate control for an encoder made for `most`.
    pub(crate) fn new(most: Target) -> Self {
        Self {
            most,
            current: most,
            frames: VecDeque::new(),
            spent: VecDeque::new(),
            picture: None,
            room_since: None,
            slower_since: None,
            too_much: None,
        }
    }

    /// Takes note that a frame of `size` was given to the encoder at `now`,
    /// one of the source or a picture sent again, and that the encoder made
    /// of it `bytes`, a keyframe or not.
    pub(crate) fn encoded(&mut self, size: Size, bytes: usize, keyframe: bool, now: Instant) {
        self.picture = Some(size);
        if self.frames.len() >= MOST_COUNTED {
            self.frames.pop_front();
        }
        self.frames.push_back(now);
        if !keyframe {
            if self.spent.len() >= MOST_COUNTED {
                self.spent.pop_front();
            }
            let bits = u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(8);
            self.spent.push_back((now, bits));
        }
    }

    /// What the encoder should be told from `now` on, when the connection
    /// says it carries `carried` bits a second and the client is sent no
    /// more than `client_most` frames a second, if it said so: a new
    /// target, if it is due.
    pub(crate) fn decide(
        &mut self,
        now: Instant,
        carried: Option<u64>,
        client_most: Option<NonZeroU16>,
    ) -> Option<Target> {
        let frame_rate = self.frame_rate(now);
        // The frames the client is not sent are left out before they reach
        // the encoder, so it is given no more than that, from now on: told
        // more, it would spend less on each frame than it may.
        let frame_rate = client_most.map_or(frame_rate, |most| frame_rate.min(most.into()));
        let bitrate = self.bitrate(now, carried, frame_rate);
        let decided = Target {
            bitrate,
            frame_rate,
        };
        (decided != self.current).then(|| {
            self.current = decided;
            self.spent.clear();
            decided
        })
    }

    /// The frames a second to tell the encoder of at `now`.
    ///
    /// A source that gives more than it was told of is told more at once:
    /// the encoder would spend more than the bitrate. One that gives fewer
    /// is told fewer once it has kept to them for [`SLOWER_FOR`]: until
    /// then the encoder spends less, which costs nothing but quality. A
    /// source that gives nothing is a screen that stands still, and the
    /// rate it gives when it moves again is the one that counts.
    fn frame_rate(&mut self, now: Instant) -> NonZeroU32 {
        while self
            .frames
            .front()
            .is_some_and(|&frame| now.saturating_duration_since(frame) >= MEASURED_OVER)
        {
            self.frames.pop_front();
        }
        let counted = u32::try_from(self.frames.len()).unwrap_or(u32::MAX);
        let told = self.current.frame_rate;
        let base = self.most.frame_rate;

        if scale(u64::from(told.get()), FRAME_RATE_SLACK) < u64::from(counted) {
            self.slower_since = None;
            return frame_rate_for(counted, base);
        }
        let slower = frame_rate_for(counted, base);
        if counted == 0 || slower >= told {
            self.slower_since = None;
            return told;
        }
        let since = *self.slower_since.get_or_insert(now);
        if now.saturating_duration_since(since) < SLOWER_FOR {
            return told;
        }
        self.slower_since = None;
        slower
    }

    /// The bitrate to ask for at `now`, of a connection that carries
    /// `carried`, for frames at `frame_rate`.
    fn bitrate(
        &mut self,
        now: Instant,
        carried: Option<u64>,
        frame_rate: NonZeroU32,
    ) -> NonZeroU32 {
        let most = self.most.bitrate;
        let current = self.current.bitrate;
        let floor = self.floor(frame_rate);
        let within = |bits: u64| {
            let bits = bits.max(floor).min(u64::from(most.get()));
            u32::try_from(bits)
                .ok()
                .and_then(NonZeroU32::new)
                .unwrap_or(most)
        };
        // What the encoder spends for each bit it is asked for, when that
        // is more than one: the connection carries what it spends. A
        // connection that has not found a limit is taken to have none.
        let spends = self.overspending(now);
        let asked_for = |bits: u64| bits.saturating_mul(spends.1) / spends.0;
        let (allowed, ceiling) = match carried {
            None => (most, most),
            Some(carried) => (
                within(step_below(asked_for(scale(carried, SHARE)))),
                within(asked_for(scale(carried, CEILING))),
            ),
        };

        if current > ceiling {
            self.room_since = None;
            let since = |last: &TooMuch| now.saturating_duration_since(last.at);
            self.too_much = Some(match self.too_much {
                // Still coming down from the last: the connection's
                // estimate falls a little at a time.
                Some(last) if since(&last) < last.wait => last,
                Some(last) if current >= last.bitrate && since(&last) < REMEMBERED => TooMuch {
                    at: now,
                    wait: (last.wait * 2).min(LONGEST_RETRY),
                    ..last
                },
                _ => TooMuch {
                    bitrate: current,
                    at: now,
                    wait: FIRST_RETRY,
                },
            });
            return allowed;
        }
        if allowed <= current {
            self.room_since = None;
            return current;
        }
        let since = *self.room_since.get_or_insert(now);
        if now.saturating_duration_since(since) < ROOM_FOR {
            return current;
        }
        let up_to = match self.too_much {
            Some(too_much) if now.saturating_duration_since(too_much.at) < too_much.wait => within(
                step_below(u64::from(too_much.bitrate.get()).saturating_sub(1)),
            ),
            _ => allowed,
        };
        // One step up at a time. The room the connection shows is not all
        // tried: it grows while the stream uses half of it, so it says
        // more than the link carries, and a step up is how the stream finds
        // out whether the link carries it. A step that is too much fills
        // the link's queue by as little as a step can (ADR 0039).
        let next = within(step_above(u64::from(current.get())));
        let raised = allowed.min(up_to).min(next);
        if raised > current {
            self.room_since = None;
        }
        raised.max(current)
    }

    /// The bits the encoder has spent on a frame lately, and the bits it is
    /// asked to spend on one, if it spent more; one and one otherwise, or
    /// before it has made [`FEWEST_JUDGED`] frames that are not keyframes
    /// since it was last told a rate.
    fn overspending(&mut self, now: Instant) -> (u64, u64) {
        while self
            .spent
            .front()
            .is_some_and(|&(frame, _)| now.saturating_duration_since(frame) >= MEASURED_OVER)
        {
            self.spent.pop_front();
        }
        let frames = u64::try_from(self.spent.len()).unwrap_or(u64::MAX);
        let spent: u64 = self.spent.iter().map(|&(_, bits)| bits).sum();
        let asked =
            u64::from(self.current.bitrate.get()) / u64::from(self.current.frame_rate.get());
        let per_frame = spent / frames.max(1);
        if self.spent.len() < FEWEST_JUDGED || per_frame <= asked || asked == 0 {
            return (1, 1);
        }
        (per_frame, asked)
    }

    /// The least bitrate worth asking for frames at `frame_rate` of the
    /// last picture: [`FLOOR`] bits a pixel. Nothing before the first.
    fn floor(&self, frame_rate: NonZeroU32) -> u64 {
        let Some(size) = self.picture else { return 0 };
        let bits = u64::from(size.width)
            .saturating_mul(u64::from(size.height))
            .saturating_mul(u64::from(frame_rate.get()));
        scale(bits, FLOOR)
    }

    /// What the encoder is asked for, by a connection that carries
    /// `carried`.
    pub(crate) fn asked(&self, carried: Option<u64>) -> Asked {
        Asked {
            target: self.current,
            carried,
        }
    }
}

/// The least frames a second an encoder is told of: the pace at which a
/// picture that stands is sent again. A source slower than that still gives
/// a frame no more than a frame at that pace may take, so that no frame
/// takes longer to cross the connection than the next one takes to come.
fn least_frame_rate() -> u32 {
    let pace = STILL_AFTER.as_millis().max(1);
    u32::try_from(1_000 / pace).unwrap_or(1).max(1)
}

/// The frames a second to tell of a source that gives `counted`: the least
/// of the rates `base` doubled or halved that is as many, and never fewer
/// than [`least_frame_rate`] unless `base` itself is.
fn frame_rate_for(counted: u32, base: NonZeroU32) -> NonZeroU32 {
    let least = least_frame_rate().min(base.get());
    let mut rate = base.get();
    while rate < counted {
        rate = rate.saturating_mul(2);
        if rate == u32::MAX {
            break;
        }
    }
    while rate / 2 >= counted && rate / 2 >= least {
        rate /= 2;
    }
    NonZeroU32::new(rate).unwrap_or(base)
}

/// The step of [`STEPS`] at or below `bits`.
fn step_below(bits: u64) -> u64 {
    let Some(octave) = bits.checked_ilog2() else {
        return 0;
    };
    let power = 1_u64 << octave;
    STEPS
        .iter()
        .map(|&fraction| scale(power, fraction))
        .filter(|&step| step <= bits)
        .max()
        .unwrap_or(power)
}

/// The step of [`STEPS`] just above `bits`.
fn step_above(bits: u64) -> u64 {
    let octave = bits.checked_ilog2().unwrap_or(0);
    let power = 1_u64 << octave;
    STEPS
        .iter()
        .map(|&fraction| scale(power, fraction))
        .chain(std::iter::once(power.saturating_mul(2)))
        .find(|&step| step > bits)
        .unwrap_or(u64::MAX)
}

/// `value` multiplied by the fraction `by`.
fn scale(value: u64, (numerator, denominator): (u64, u64)) -> u64 {
    value.saturating_mul(numerator) / denominator
}

#[cfg(test)]
mod tests;
