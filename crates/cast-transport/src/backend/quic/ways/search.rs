//! Looks for a direct path whenever a connection has none.
//!
//! The client asks and decides, as in ADR 0043; the host helps whenever its
//! client asks. What it takes blocks, so each search runs on a thread of its
//! own.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use super::super::direct::{self, Direct, Found};
use super::{State, Ways};

/// How long a client waits before it looks for a path again: after a path
/// that lasted, and then twice as long after every search that found none,
/// up to [`LONGEST_WAIT`]. What stood between the two may be gone at once,
/// as when a router forgot them, or never.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);

/// How long a path has to last for the waits to begin anew. One that is found
/// and dies over and over costs a picture that stands still each time.
const LASTED: Duration = Duration::from_secs(60);

/// What a side needs to find another path.
#[derive(Debug)]
pub(in super::super) enum Search {
    /// A client looks for one, and connects over it with this.
    Client(Direct, Box<quinn::ClientConfig>),
    /// A host helps, and accepts its client's connection over it with this.
    Host(Direct, Box<quinn::ServerConfig>),
}

impl Search {
    /// Looks for a path for `ways`, whose first connection is `first`,
    /// whenever they have none, until either has ended. They begin on one if
    /// `found` says so.
    pub(super) async fn run(self, ways: Arc<Ways>, first: quinn::Connection, found: bool) {
        let looking = async {
            match self {
                Self::Client(direct, config) => look(&ways, &first, direct, *config, found).await,
                Self::Host(direct, config) => help(&ways, &first, direct, *config).await,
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

/// The client's side.
async fn look(
    ways: &Arc<Ways>,
    first: &quinn::Connection,
    direct: Direct,
    config: quinn::ClientConfig,
    found: bool,
) {
    let mut waits = Waits::default();
    let mut found_at = found.then(Instant::now);
    loop {
        ways.until(|state: &mut State| state.direct.is_none().then_some(()))
            .await;
        if found_at.take().is_some_and(|at| at.elapsed() >= LASTED) {
            waits = Waits::default();
        }
        tokio::time::sleep(waits.next_wait()).await;

        let (first, direct, config) = (first.clone(), direct.clone(), config.clone());
        let search = move || direct::to_the_host(&first, &direct, config);
        if let Some(path) = on_a_thread(search).await
            && ways.adopt(path)
        {
            found_at = Some(Instant::now());
        }
    }
}

/// The host's side. A client is helped no more often than it has any reason
/// to ask.
async fn help(
    ways: &Arc<Ways>,
    first: &quinn::Connection,
    direct: Direct,
    config: quinn::ServerConfig,
) {
    while let Ok(streams) = first.accept_bi().await {
        let next = tokio::time::Instant::now() + FIRST_WAIT;
        let (first, direct, config) = (first.clone(), direct.clone(), config.clone());
        let search = move || direct::help_the_client(&first, streams, &direct, config);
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
    fn next_wait(&mut self) -> Duration {
        let wait = self.next;
        self.next = (wait * 2).min(LONGEST_WAIT);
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
}
