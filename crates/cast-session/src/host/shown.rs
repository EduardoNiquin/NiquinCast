//! Which part of the desktop a client is shown, while that may change.
//!
//! A display that is streamed may be given another size or another place. The
//! source of the frames knows once it captures the display anew, on the
//! thread that streams; the one that listens goes by it when it moves the
//! pointer for the client.

use std::sync::{Arc, Mutex, PoisonError};

use cast_capture::Region;

/// The part of the desktop that is shown now. A clone is the same.
#[derive(Debug, Clone)]
pub(super) struct Shown(Arc<Mutex<Region>>);

impl Shown {
    /// At first, `region` is shown.
    pub(super) fn from(region: Region) -> Self {
        Self(Arc::new(Mutex::new(region)))
    }

    /// The part that is shown now.
    pub(super) fn now(&self) -> Region {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes note of what the source of the frames says that it shows. One
    /// that cannot say shows what it did, as far as anybody knows.
    pub(super) fn follow(&self, region: Option<Region>) {
        let Some(region) = region else { return };
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *shown != region {
            tracing::info!(
                ?region,
                "what the client controls has another size or place"
            );
            *shown = region;
        }
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::*;

    #[test]
    fn a_source_that_cannot_say_what_it_shows_changes_nothing() {
        let known = Region {
            x: 1_080,
            y: 0,
            size: Size::new(2_560, 1_440),
        };
        let shown = Shown::from(known);

        shown.follow(None);

        assert_eq!(shown.now(), known);
    }
}
