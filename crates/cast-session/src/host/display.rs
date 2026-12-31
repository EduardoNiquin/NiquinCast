//! How many frames a second the display of a client shows, by what the client
//! says: as many as the source is asked for.

use std::num::{NonZeroU16, NonZeroU32};
use std::time::Instant;

use cast_capture::Capturer;

use super::spaced::Spaced;

/// The fewest frames a second a source is asked for, whatever a client says of
/// its display: what the slowest that people watch have.
const FEWEST: u16 = 24;

/// The most, which few displays have. A source gives no more than its own
/// screen has, so this only keeps a number that is no display's from going any
/// further.
const MOST: u16 = 500;

/// The display of a client.
#[derive(Debug, Default)]
pub(super) struct ClientDisplay {
    /// How often it refreshes a second, if the client says.
    refreshes: Spaced<Option<NonZeroU16>>,
    /// What the source was asked for by that.
    asked_for: Option<NonZeroU32>,
}

impl ClientDisplay {
    /// Takes note that the client said, at `now`, how often its display
    /// `refreshes`, or that it does not know.
    pub(super) fn said(&mut self, refreshes: Option<NonZeroU16>, now: Instant) {
        self.refreshes.said(refreshes, now);
    }

    /// Has `source` give as many frames as are seen there from `now` on, if
    /// that is another number than before.
    pub(super) fn keep(&mut self, source: &mut dyn Capturer, now: Instant) {
        let shows = self.shows(now);
        if shows != self.asked_for {
            tracing::info!(frame_rate = shows, "the client's display was heard of");
            self.asked_for = shows;
            source.keep_to_rate(shows);
        }
    }

    /// The most frames a second that are seen there from `now` on, or none
    /// where the client does not say. It changes once a second at the most: a
    /// source may begin anew for it.
    fn shows(&mut self, now: Instant) -> Option<NonZeroU32> {
        let refreshes = self.refreshes.settle(now)?;
        NonZeroU32::new(refreshes.get().clamp(FEWEST, MOST).into())
    }
}

#[cfg(test)]
mod tests {
    use super::super::spaced::CHANGE_SPACING;
    use super::*;

    #[test]
    fn a_display_shows_as_many_frames_as_it_refreshes_within_what_displays_do() {
        let now = Instant::now();
        let shows = |refreshes| {
            let mut display = ClientDisplay::default();
            display.said(NonZeroU16::new(refreshes), now);
            display.shows(now).map(NonZeroU32::get)
        };

        assert_eq!(ClientDisplay::default().shows(now), None);
        for refreshes in [24, 60, 165, 500] {
            assert_eq!(shows(refreshes), Some(refreshes.into()));
        }
        assert_eq!(shows(1), Some(24));
        assert_eq!(shows(u16::MAX), Some(500));
        assert_eq!(shows(0), None);
    }

    #[test]
    fn a_client_that_says_another_number_all_the_time_changes_little() {
        let now = Instant::now();
        let mut display = ClientDisplay::default();
        for refreshes in 60..160 {
            display.said(NonZeroU16::new(refreshes), now);
        }

        assert_eq!(display.shows(now), NonZeroU32::new(60));
        assert_eq!(display.shows(now + CHANGE_SPACING), NonZeroU32::new(159));
    }
}
