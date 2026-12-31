//! How many frames a second a host sends its client: no more than the
//! client says its decoder decodes, nor than the bitrate is enough for.
//!
//! A frame that is not due yet is held back before it is encoded, as one is
//! while the connection is congested, and left out when a newer one comes
//! first.

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use super::spaced::Spaced;

/// The frames a second a client is sent at the most, and when the next one
/// may go.
#[derive(Debug, Default)]
pub(crate) struct Pace {
    /// The most frames a second the client said it is to be sent, if any.
    client: Spaced<Option<NonZeroU16>>,
    /// The most frames a second the bitrate is enough for, if it is not
    /// enough for all.
    affordable: Option<NonZeroU16>,
    /// When the next frame may go, while there is a most.
    due: Option<Instant>,
}

impl Pace {
    /// Takes note that the client said, at `now`, that it is to be sent
    /// `most` frames a second at the most, or as many as there are.
    pub(crate) fn asked(&mut self, most: Option<NonZeroU16>, now: Instant) {
        self.client.said(most, now);
        self.forget_if_free();
    }

    /// Puts what the client said last in force at `now`, if it is time to,
    /// and returns the most frames a second it is sent by that.
    pub(crate) fn settle(&mut self, now: Instant) -> Option<NonZeroU16> {
        let most = self.client.settle(now);
        self.forget_if_free();
        most
    }

    /// The most frames a second the client decodes, if it said so.
    pub(crate) const fn decodes(&self) -> Option<NonZeroU16> {
        self.client.in_force()
    }

    /// Takes note that the bitrate is enough for `most` frames a second, or
    /// for as many as there are.
    pub(crate) fn afford(&mut self, most: Option<NonZeroU16>) {
        self.affordable = most;
        self.forget_if_free();
    }

    /// The most frames a second the client is sent now, if not all.
    fn most(&self) -> Option<NonZeroU16> {
        let both = [self.decodes(), self.affordable];
        both.into_iter().flatten().min()
    }

    /// Lets the next frame go at once when no most is left.
    fn forget_if_free(&mut self) {
        if self.most().is_none() {
            self.due = None;
        }
    }

    /// From when on the next frame may go, while the client is sent only so
    /// many.
    pub(crate) const fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Takes note that a frame went at `now`.
    ///
    /// The next one is due a frame's time after this one was due, and not
    /// after it went: a frame held back until the host looked again does
    /// not slow the stream below what the client said. Once the stream has
    /// fallen more than a frame behind, as a screen that stood still does,
    /// it counts from now: a client is never sent two frames at once to
    /// make up for a pause.
    pub(crate) fn sent(&mut self, now: Instant) {
        let Some(most) = self.most() else {
            return;
        };
        let interval = Duration::from_secs(1) / u32::from(most.get());
        let from = match self.due {
            Some(due) if now < due + interval => due,
            _ => now,
        };
        self.due = Some(from + interval);
    }
}

#[cfg(test)]
mod tests {
    use super::super::spaced::CHANGE_SPACING;
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn most(frames: u16) -> Option<NonZeroU16> {
        NonZeroU16::new(frames)
    }

    /// Whether a frame may go at `now`.
    fn allows(pace: &Pace, now: Instant) -> bool {
        pace.due().is_none_or(|due| now >= due)
    }

    /// The moments among `offered` at which a frame goes, each held back
    /// until the first moment at or after which `pace` allows it, as the
    /// host looks again every `looks` while it holds a frame. Newer frames
    /// replace one that is held.
    fn sent(pace: &mut Pace, offered: &[Instant], looks: Duration, until: Instant) -> usize {
        let mut sent = 0;
        let mut held = None;
        let mut offered = offered.iter().copied().peekable();
        let mut now = *offered.peek().unwrap();
        while now < until {
            while offered.next_if(|&at| at <= now).is_some() {
                held = Some(());
            }
            if held.is_some() && allows(pace, now) {
                held = None;
                pace.sent(now);
                sent += 1;
            }
            let next_look = now + looks;
            now = offered.peek().map_or(next_look, |&at| at.min(next_look));
        }
        sent
    }

    #[test]
    fn a_client_that_says_nothing_is_sent_every_frame() {
        let start = Instant::now();
        let mut pace = Pace::default();

        for frame in 0..100 {
            let now = start + MS * frame;
            assert!(allows(&pace, now));
            pace.sent(now);
        }
        assert_eq!(pace.most(), None);
    }

    #[test]
    fn a_source_of_60_frames_a_second_sends_40_to_a_client_that_decodes_40() {
        let start = Instant::now();
        let mut pace = Pace::default();
        pace.asked(most(40), start);
        // 60 frames a second for ten seconds, looked at again every 5 ms.
        let offered: Vec<Instant> = (0..600).map(|frame| start + frame * 50 * MS / 3).collect();

        let sent = sent(&mut pace, &offered, 5 * MS, start + 10_000 * MS);

        assert!((399..=401).contains(&sent), "sent {sent} in ten seconds");
    }

    #[test]
    fn a_frame_that_waited_for_the_host_to_look_again_does_not_slow_the_stream() {
        let start = Instant::now();
        let mut pace = Pace::default();
        pace.asked(most(40), start);
        // A frame every millisecond, looked at again only every 7 ms: each
        // goes up to 7 ms after it is due.
        let offered: Vec<Instant> = (0..10_000).map(|frame| start + frame * MS).collect();

        let sent = sent(&mut pace, &offered, 7 * MS, start + 10_000 * MS);

        assert!((399..=401).contains(&sent), "sent {sent} in ten seconds");
    }

    #[test]
    fn a_stream_that_stood_still_does_not_make_up_for_it_with_frames_at_once() {
        let start = Instant::now();
        let mut pace = Pace::default();
        pace.asked(most(10), start);
        pace.sent(start);

        // The screen stood still for a second, then changes every
        // millisecond.
        let moves = start + 1_000 * MS;
        pace.sent(moves);

        assert!(!allows(&pace, moves + 99 * MS));
        assert!(allows(&pace, moves + 100 * MS));
    }

    #[test]
    fn the_client_is_sent_the_fewer_of_what_it_decodes_and_what_the_bitrate_is_enough_for() {
        let start = Instant::now();
        let mut pace = Pace::default();
        pace.asked(most(100), start);
        pace.afford(most(60));
        assert_eq!(pace.most(), most(60));

        // What it decodes is told as it is, for whoever reports it.
        assert_eq!(pace.settle(start), most(100));

        pace.afford(None);
        assert_eq!(pace.most(), most(100));
        pace.sent(start);
        pace.asked(None, start + CHANGE_SPACING);
        pace.afford(most(60));
        assert!(pace.due().is_none());
        assert_eq!(pace.most(), most(60));
    }

    #[test]
    fn a_client_that_keeps_up_again_is_sent_every_frame_at_once() {
        let start = Instant::now();
        let mut pace = Pace::default();
        pace.asked(most(1), start);
        pace.sent(start);
        assert!(!allows(&pace, start + 500 * MS));

        pace.asked(None, start + CHANGE_SPACING);

        assert!(allows(&pace, start + CHANGE_SPACING));
    }
}
