//! What the title bar of the window says.
//!
//! A desktop that draws the title bars itself puts its picture together anew
//! when one changes. A frame that is handed over a moment later then comes
//! after the desktop has begun, is shown a refresh late, and has the next one
//! wait behind it (ADR 0083). So a title that changes goes with a frame, and by
//! itself only once frames are rare.

use std::time::{Duration, Instant};

/// How long a title that has changed waits for a frame to go with.
const PATIENCE: Duration = Duration::from_millis(100);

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

    /// Whether the title bar has to say it by now without a frame.
    pub(super) fn is_overdue(&self, now: Instant) -> bool {
        let since = self.next.as_ref().map(|(_, since)| *since);
        since.is_some_and(|since| now.saturating_duration_since(since) >= PATIENCE)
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
    fn a_title_waits_for_a_frame_and_then_no_longer() {
        let start = Instant::now();
        let mut title = Title::new("test");
        assert_eq!(title.take(), None);
        assert!(!title.is_overdue(start + 2 * PATIENCE));

        title.say("60 fps", start);
        // It waits from the first change that the title bar does not say.
        title.say("59 fps", start + PATIENCE / 2);

        assert!(!title.is_overdue(start + PATIENCE / 2));
        assert!(title.is_overdue(start + PATIENCE));
        assert_eq!(title.take().as_deref(), Some("test \u{b7} 59 fps"));
        assert_eq!(title.take(), None);
        assert!(!title.is_overdue(start + 2 * PATIENCE));
    }
}
