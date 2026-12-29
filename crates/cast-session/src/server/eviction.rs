//! That a client is to leave the place it has, since when and why.

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use cast_proto::Refusal;

use crate::StopSignal;

/// Raised when the place is taken from its holder, with what the client is
/// told. The first reason is the one that counts. A clone is the same one.
#[derive(Debug, Clone, Default)]
pub(super) struct Eviction {
    signal: StopSignal,
    ordered: Arc<OnceLock<(Refusal, Instant)>>,
}

impl Eviction {
    pub(super) fn order(&self, why: Refusal) {
        // Said before it is raised: whoever sees it raised asks why.
        let _ = self.ordered.set((why, Instant::now()));
        self.signal.request();
    }

    /// Requested once this is ordered.
    pub(super) fn signal(&self) -> &StopSignal {
        &self.signal
    }

    /// Why it was ordered, if it was.
    pub(super) fn reason(&self) -> Option<Refusal> {
        self.ordered.get().map(|(why, _)| *why)
    }

    /// When it was ordered, if it was.
    pub(super) fn since(&self) -> Option<Instant> {
        self.ordered.get().map(|(_, since)| *since)
    }
}
