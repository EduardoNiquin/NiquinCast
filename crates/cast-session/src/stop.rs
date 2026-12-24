//! The request to stop a running pipeline.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Asks pipelines to stop, from any thread.
///
/// A pipeline blocks the thread that runs it, so the request has to come
/// from another one. Every clone of a signal makes the same request, and a
/// request, once made, stays made.
///
/// A pipeline looks at its signal between two frames, and many times a
/// second while it waits for its peer.
#[derive(Debug, Clone, Default)]
pub struct StopSignal {
    requested: Arc<AtomicBool>,
}

impl StopSignal {
    /// The longest anything should wait before it looks at its signal
    /// again: for a peer, for a frame, for a client. Short enough for a
    /// stop to feel immediate.
    pub const CHECK_INTERVAL: Duration = Duration::from_millis(50);

    /// Creates a signal that has not been raised.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks every pipeline that runs with this signal to stop.
    pub fn request(&self) {
        self.requested.store(true, Ordering::Relaxed);
    }

    /// Whether a stop has been requested.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Relaxed)
    }
}

/// Requests a stop when it is dropped: of a thread that has to end when
/// another does, however that one ends, by returning or by panicking.
#[derive(Debug)]
pub(crate) struct RequestOnDrop<'a>(pub(crate) &'a StopSignal);

impl Drop for RequestOnDrop<'_> {
    fn drop(&mut self) {
        self.0.request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_requested_until_somebody_asks() {
        assert!(!StopSignal::new().is_requested());
    }

    #[test]
    fn a_request_reaches_every_clone_and_stays() {
        let signal = StopSignal::new();
        let clone = signal.clone();

        clone.request();

        assert!(signal.is_requested());
        assert!(signal.is_requested(), "asking must not clear the request");
    }
}
