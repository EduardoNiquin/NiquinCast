//! Looks for a direct path whenever a connection has none.
//!
//! The client asks and decides, as in ADR 0043; the host helps whenever its
//! client asks. What it takes blocks, so each search runs on a thread of its
//! own.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_core::going::{By, Going};
use tokio::sync::oneshot;

use super::super::datagrams::newest_round_trip;
use super::super::direct::{self, Direct, Found, Offer};
use super::beat::BEAT_INTERVAL;
use super::{State, Ways};

/// How long a client waits before it looks for a path again, once it has
/// looked at the very beginning: after a path that lasted, and then twice as
/// long after every search that found none, up to [`LONGEST_WAIT`]. What stood between the two may be gone at once,
/// as when a router forgot them, or never.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_mins(5);

/// How long the first way is looked at before it counts as a long one. One
/// answer that is late says little of it: either machine may have been busy
/// at that moment, as it is when a stream begins.
const MEASURED: Duration = Duration::from_secs(1);

/// Between the two beats that measure it. A peer may wait before it
/// acknowledges one packet, for longer than the way takes between two that
/// are near, and does not for the second of two.
const IN_A_ROW: Duration = Duration::from_millis(5);

/// How long a path has to last for the waits to begin anew. One that is found
/// and dies over and over costs a picture that stands still each time.
const LASTED: Duration = Duration::from_mins(1);

/// How much longer than a relay a direct path may take there and back, and
/// still be the one that is taken: about a frame. What goes by the relay is
/// traffic that the user pays for, and one more machine that has to work.
const WORTH_A_RELAY: Duration = Duration::from_millis(20);

/// What a side needs to find another path.
#[derive(Debug)]
pub(in super::super) enum Search {
    /// A client looks for one, and connects over it with this.
    Client(Direct, Box<quinn::ClientConfig>),
    /// A host helps its client, if this is for it.
    Host(Arc<Offer>),
}

impl Search {
    /// Looks for a path for `ways`, whose first connection is `first`,
    /// whenever they have none, until either has ended.
    pub(super) async fn run(self, ways: Arc<Ways>, first: quinn::Connection) {
        let looking = async {
            match self {
                Self::Client(direct, config) => look(&ways, &first, direct, *config).await,
                Self::Host(offer) => help(&ways, &first, &offer).await,
            }
        };
        let over = ways.until(|state| state.ended.is_some().then_some(()));
        tokio::select! {
            () = looking => {}
            () = over => {}
            _ = first.closed() => {}
        }
    }
}

/// The client's side. Where the two are near each other anyway it does not
/// look, and asks nobody for its address, until that changes.
async fn look(
    ways: &Arc<Ways>,
    first: &quinn::Connection,
    direct: Direct,
    config: quinn::ClientConfig,
) {
    let is_relayed = ways.begins_by == By::Server;
    let longer = if is_relayed {
        WORTH_A_RELAY
    } else {
        Duration::ZERO
    };
    // Without a wait: the stream goes on meanwhile.
    let mut waits = Waits::from_now();
    let mut found_at: Option<Instant> = None;
    loop {
        ways.until(|state: &mut State| state.direct.is_none().then_some(()))
            .await;
        if found_at.take().is_some_and(|at| at.elapsed() >= LASTED) {
            waits = Waits::default();
        }
        tokio::time::sleep(waits.next_wait()).await;
        if !is_relayed && !is_far(ways, first).await {
            continue;
        }

        let (first, direct, config) = (first.clone(), direct.clone(), config.clone());
        let search = move || direct::to_the_host(&first, longer, &direct, config);
        if let Some(path) = on_a_thread(search).await
            && ways.adopt(path)
        {
            found_at = Some(Instant::now());
        }
    }
}

/// Whether the two ends of `first` may have a shorter way that somebody would
/// notice: nothing that goes there and back in the time that this looks is
/// [near](Going::FAR). Has `ways` say more meanwhile, to be answered.
async fn is_far(ways: &Ways, first: &quinn::Connection) -> bool {
    let is_near = async {
        while newest_round_trip(first).is_none_or(|newest| newest >= Going::FAR) {
            ways.say_now.notify_one();
            tokio::time::sleep(IN_A_ROW).await;
            ways.say_now.notify_one();
            tokio::time::sleep(BEAT_INTERVAL.saturating_sub(IN_A_ROW)).await;
        }
    };
    tokio::time::timeout(MEASURED, is_near).await.is_err()
}

/// The host's side. A client is helped no more often than it has any reason
/// to ask, and only while the host knows it.
async fn help(ways: &Arc<Ways>, first: &quinn::Connection, offer: &Arc<Offer>) {
    while let Ok(streams) = first.accept_bi().await {
        let next = tokio::time::Instant::now() + FIRST_WAIT;
        let (first, offer) = (first.clone(), Arc::clone(offer));
        let search = move || direct::help_the_client(&first, streams, &offer);
        if let Some(path) = on_a_thread(search).await {
            ways.adopt(path);
        }
        tokio::time::sleep_until(next).await;
    }
}

/// What `search` finds, which blocks. If nobody waits for it any more, it
/// ends by itself as soon as it finds the first connection closed.
async fn on_a_thread(search: impl FnOnce() -> Option<Found> + Send + 'static) -> Option<Found> {
    let (done, found) = oneshot::channel();
    thread::spawn(move || {
        let _ = done.send(search());
    });
    found.await.ok()?
}

/// How long to wait before each search.
#[derive(Debug)]
struct Waits {
    next: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self { next: FIRST_WAIT }
    }
}

impl Waits {
    /// Those of a side that has not looked at all.
    fn from_now() -> Self {
        Self {
            next: Duration::ZERO,
        }
    }

    fn next_wait(&mut self) -> Duration {
        let wait = self.next;
        self.next = (wait * 2).clamp(FIRST_WAIT, LONGEST_WAIT);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_finds_no_path_looks_less_and_less_often() {
        let mut waits = Waits::default();

        let seconds: Vec<u64> = (0..11).map(|_| waits.next_wait().as_secs()).collect();

        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
    }

    #[test]
    fn a_client_looks_at_once_when_the_connection_begins() {
        let mut waits = Waits::from_now();

        let seconds: Vec<u64> = (0..4).map(|_| waits.next_wait().as_secs()).collect();

        assert_eq!(seconds, [0, 1, 2, 4]);
    }
}
