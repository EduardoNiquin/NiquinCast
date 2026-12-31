//! How many frames a second a host sends its client: no more than the
//! client says its decoder decodes.
//!
//! A frame that is not due yet is held back before it is encoded, as one is
//! while the connection is congested, and left out when a newer one comes
//! first. What the client says takes effect at once, and after that no more
//! often than every [`CHANGE_SPACING`], with the newest it said: each change
//! of the frames a second costs an encoder that keeps to a rate a keyframe
//! (ADR 0035).

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

/// The least time between two changes of what a client is sent, by what it
/// says. A client that says more often is heard less often, with the newest
/// thing it said.
pub(crate) const CHANGE_SPACING: Duration = Duration::from_secs(1);

/// The frames a second a client is sent at the most, and when the next one
/// may go.
#[derive(Debug, Default)]
pub(crate) struct Pace {
    /// What the client said last: the most frames a second it is to be
    /// sent, if any.
    asked: Option<NonZeroU16>,
    /// The most frames a second the client is sent now, if it said so.
    most: Option<NonZeroU16>,
    /// When what is in force last changed.
    changed_at: Option<Instant>,
    /// When the next frame may go, while there is a most.
    due: Option<Instant>,
}

impl Pace {
    /// Takes note that the client said, at `now`, that it is to be sent
    /// `most` frames a second at the most, or as many as there are.
    pub(crate) fn asked(&mut self, most: Option<NonZeroU16>, now: Instant) {
        self.asked = most;
        self.settle(now);
    }

    /// Puts what the client said last in force at `now`, if it is time to,
    /// and returns the most frames a second the client is sent then.
    pub(crate) fn settle(&mut self, now: Instant) -> Option<NonZeroU16> {
        let spaced = |at: Instant| now.saturating_duration_since(at) >= CHANGE_SPACING;
        if self.asked != self.most && self.changed_at.is_none_or(spaced) {
            self.most = self.asked;
            self.changed_at = Some(now);
            if self.most.is_none() {
                self.due = None;
            }
        }
        self.most
    }

    /// The most frames a second the client is sent now, if it said so.
    pub(crate) const fn most(&self) -> Option<NonZeroU16> {
        self.most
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
        let Some(most) = self.most else {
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
    fn what_a_client_says_takes_effect_at_once_and_then_once_a_second_with_the_newest() {
        let start = Instant::now();
        let mut pace = Pace::default();

        pace.asked(most(40), start);
        assert_eq!(pace.most(), most(40));

        pace.asked(most(30), start + 100 * MS);
        pace.asked(most(20), start + 200 * MS);
        pace.settle(start + 999 * MS);
        assert_eq!(pace.most(), most(40), "changed within a second");

        pace.settle(start + CHANGE_SPACING);
        assert_eq!(pace.most(), most(20));

        // Said again, it changes nothing, and does not hold back what comes
        // after it.
        pace.asked(most(20), start + 2_000 * MS);
        pace.asked(None, start + 2_100 * MS);
        assert_eq!(pace.most(), None);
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

    #[test]
    fn the_spacing_of_changes_is_the_one_the_protocol_document_gives() {
        assert_eq!(CHANGE_SPACING, Duration::from_secs(1));
    }
}
