//! What the title bar of the window says.
//!
//! A desktop that draws the title bars itself puts its picture together anew
//! when one changes. It has the title before it has the picture of a frame that
//! was handed over with it, which the graphics card still draws, and so shows
//! that frame a refresh late (ADR 0090). A title that changes takes a refresh
//! from the frames, then, and waits for one that none has come for.

use std::time::{Duration, Instant};

/// How long a title that has changed waits for a frame to go with, where nobody
/// knows which refreshes go without one.
const PATIENCE: Duration = Duration::from_millis(100);

/// How long it waits for a refresh without a frame before it is given one: a
/// stream as fast as its display may leave none.
const LONGEST: Duration = Duration::from_secs(10);

/// The title of a window: its own, and the caption of the stream after it.
#[derive(Debug)]
pub(super) struct Title {
    own: String,
    /// What the title bar is to say and does not say yet, and since when.
    next: Option<(String, Instant)>,
}

impl Title {
    /// One that says `own` alone, as the title bar does.
    pub(super) fn new(own: &str) -> Self {
        Self {
            own: own.to_owned(),
            next: None,
        }
    }

    /// Has it say `caption` too, from `now` on, in place of the one before.
    pub(super) fn say(&mut self, caption: &str, now: Instant) {
        let since = self.next.take().map_or(now, |(_, since)| since);
        let title = format!("{} \u{b7} {caption}", self.own);
        self.next = Some((title, since));
    }

    /// Whether the title bar says something else than it has to.
    pub(super) const fn is_outdated(&self) -> bool {
        self.next.is_some()
    }

    /// Whether the title bar has to say it by now without a frame, where nobody
    /// knows when one would come.
    pub(super) fn is_overdue(&self, now: Instant) -> bool {
        self.has_waited(PATIENCE, now)
    }

    /// Whether it has to be given a refresh that a frame could have had.
    pub(super) fn is_long_overdue(&self, now: Instant) -> bool {
        self.has_waited(LONGEST, now)
    }

    fn has_waited(&self, time: Duration, now: Instant) -> bool {
        let since = self.next.as_ref().map(|(_, since)| *since);
        since.is_some_and(|since| now.saturating_duration_since(since) >= time)
    }

    /// What the title bar has to say from now on, if that is something new.
    pub(super) fn take(&mut self) -> Option<String> {
        self.next.take().map(|(title, _)| title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_waits_from_the_first_change_that_is_not_said() {
        let start = Instant::now();
        let mut title = Title::new("test");
        assert_eq!(title.take(), None);
        assert!(!title.is_overdue(start + 2 * PATIENCE));

        title.say("60 fps", start);
        // It waits from the first change that the title bar does not say.
        title.say("59 fps", start + PATIENCE / 2);

        assert!(!title.is_overdue(start + PATIENCE / 2));
        assert!(title.is_overdue(start + PATIENCE));
        assert!(!title.is_long_overdue(start + LONGEST / 2));
        assert!(title.is_long_overdue(start + LONGEST));
        assert!(title.is_outdated());
        assert_eq!(title.take().as_deref(), Some("test \u{b7} 59 fps"));
        assert_eq!(title.take(), None);
        assert!(!title.is_outdated());
        assert!(!title.is_long_overdue(start + 2 * LONGEST));
    }
}
