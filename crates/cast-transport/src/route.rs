//! By which way a connection goes.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cast_core::going::{By, Going};

/// By which way a connection goes, which may change while it lasts.
///
/// Its clones say the same, also once the connection has ended.
#[derive(Debug, Clone, Default)]
pub struct Route(Arc<Mutex<Going>>);

impl Route {
    pub(crate) fn by(way: By) -> Self {
        let route = Self::default();
        route.turns_to(way);
        route
    }

    /// How it goes now.
    #[must_use]
    pub fn now(&self) -> Going {
        *self.going()
    }

    /// Whether it goes through a [`Relay`](crate::Relay) now: a server of the
    /// user's, whose traffic it takes.
    #[must_use]
    pub fn is_relayed(&self) -> bool {
        self.now().by == By::Server
    }

    pub(crate) fn turns_to(&self, way: By) {
        self.going().by = way;
    }

    /// Takes note of what it takes there and back now.
    pub(crate) fn takes(&self, round_trip: Duration) {
        self.going().round_trip = round_trip;
    }

    /// Takes note that the peer looks for no direct path, and this side would.
    pub(crate) fn is_declined(&self) {
        self.going().is_path_declined = true;
    }

    fn going(&self) -> MutexGuard<'_, Going> {
        // Every change leaves it consistent, so it is usable even if a thread
        // panicked while holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
