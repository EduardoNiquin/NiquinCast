//! Which display a window was shown when its stream ended.
//!
//! A window whose connection was lost is back a moment later, and to its user
//! that is the same stream: it goes on with the display that it had, which its
//! user may have turned to (ADR 0079).

use std::sync::{Mutex, PoisonError};

use cast_identity::{Fingerprint, Rights};

/// What the last window that was streamed to was shown.
#[derive(Debug, Default)]
pub(super) struct LeftOff(Mutex<Option<Seen>>);

#[derive(Debug)]
struct Seen {
    client: Fingerprint,
    window: u64,
    display: String,
}

impl LeftOff {
    /// Takes note that the stream to `window` of `client` has ended, and that
    /// it showed `display`. Of a window that has no number, or a source that
    /// names no display, there is nothing to go on with.
    pub(super) fn note(&self, client: Fingerprint, window: Option<u64>, display: Option<String>) {
        let seen = window.zip(display).map(|(window, display)| Seen {
            client,
            window,
            display,
        });
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = seen;
    }

    /// The display that `window` of `client` goes on with, if it is back. One
    /// that may only watch by now sees what the user of the host has chosen.
    pub(super) fn display_of(
        &self,
        client: Fingerprint,
        window: Option<u64>,
        may: Rights,
    ) -> Option<String> {
        let seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seen.as_ref()
            .filter(|seen| may == Rights::Control && seen.client == client)
            .filter(|seen| Some(seen.window) == window)
            .map(|seen| seen.display.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_back_goes_on_with_its_display_and_no_other_window_does() {
        let (client, another) = (Fingerprint::from([1; 32]), Fingerprint::from([2; 32]));
        let left_off = LeftOff::default();
        let of = |client, window| left_off.display_of(client, window, Rights::Control);
        assert_eq!(of(client, Some(7)), None);

        left_off.note(client, Some(7), Some("right".to_owned()));

        assert_eq!(of(client, Some(7)).as_deref(), Some("right"));
        assert_eq!(of(client, Some(8)), None);
        assert_eq!(of(client, None), None);
        assert_eq!(of(another, Some(7)), None);
        assert_eq!(left_off.display_of(client, Some(7), Rights::Watch), None);

        // Another window was streamed to since, which has no number.
        left_off.note(client, None, Some("left".to_owned()));
        assert_eq!(of(client, Some(7)), None);
        assert_eq!(of(client, None), None);
    }
}
