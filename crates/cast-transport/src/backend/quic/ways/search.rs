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
use super::super::direct::{self, Direct, Found, Offer, Searched};
use super::again::{Again, Streams};
use super::beat::BEAT_INTERVAL;
use super::{State, Ways};

/// How long a client waits before it looks for a path again, once it has
/// looked at once: at the very beginning, or after a path that lasted. It waits
/// twice as long after every search that found none, up to [`LONGEST_WAIT`].
/// What stood between the two may be gone already, as when a router forgot
/// them, or never.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_mins(5);

/// How long the first way is looked at before it counts as a long one. One
/// answer that is late says little of it: either machine may have been busy
/// at that moment, as it is when a stream begins.
const MEASURED: Duration = Duration::from_secs(1);

/// A first way of which nobody has to look for that long: no machine that is
/// near is so busy that several answers in a row take it this long.
const A_LONG_WAY: Duration = Duration::from_millis(100);

/// The time in which those several leave, on which it is told.
const SEVERAL_BEATS: Duration = Duration::from_millis(150);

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
    /// A client looks for one.
    Client(Box<Looking>),
    /// A host helps its client, if this is for it, and has the client among
    /// these for when it makes its first way again.
    Host(Arc<Offer>, Option<Streams>),
}

impl Search {
    /// That of a client which looks as `direct` says and connects over what it
    /// finds with `config`. It makes the first way `again` once that is lost,
    /// if it can.
    pub(in super::super) fn by_the_client(
        direct: Direct,
        config: quinn::ClientConfig,
        again: Option<Again>,
    ) -> Self {
        Self::Client(Box::new(Looking {
            direct,
            config,
            // Without a wait: the stream goes on meanwhile.
            waits: Waits::from_now(),
            again,
        }))
    }

    /// Looks for a path for `ways`, whose first connection is `first`,
    /// whenever they have none, until they have ended.
    pub(super) async fn run(self, ways: Arc<Ways>, first: quinn::Connection) {
        let first = Searched::from_the_start(first);
        match self {
            Self::Client(mut looking) => {
                let over = ways.until(State::is_over);
                tokio::select! {
                    () = looking.run(&ways, first) => {}
                    () = over => {}
                }
            }
            Self::Host(offer, streams) => {
                if let Some(streams) = streams {
                    streams.enter(&ways, &first.connection);
                }
                help_over(ways, first, offer).await;
            }
        }
    }
}

/// The client's side of all the searches of a connection.
#[derive(Debug)]
pub(in super::super) struct Looking {
    direct: Direct,
    /// What it connects over a path with.
    config: quinn::ClientConfig,
    waits: Waits,
    again: Option<Again>,
}

impl Looking {
    /// Looks over `first`, and over each that is made in its place, until
    /// there is none.
    async fn run(&mut self, ways: &Arc<Ways>, mut first: Searched) {
        loop {
            let lost = first.connection.clone();
            tokio::select! {
                () = self.over(ways, first) => {}
                _ = lost.closed() => {}
            }
            let Some(again) = &mut self.again else { return };
            first = again.begin(ways).await;
        }
    }

    /// Looks over `first` whenever there is no path. Where the two are near
    /// each other anyway it does not, and asks nobody for its address, until
    /// that changes.
    async fn over(&mut self, ways: &Arc<Ways>, first: Searched) {
        // Beside a path the first way is measured twenty times a second.
        let is_long = || first.connection.rtt() >= A_LONG_WAY;
        let is_relayed = ways.begins_by == By::Server;
        let longer = if is_relayed {
            WORTH_A_RELAY
        } else {
            Duration::ZERO
        };
        loop {
            let had_a_path = ways.state().direct.is_some();
            ways.until(|state: &mut State| state.direct.is_none().then_some(()))
                .await;
            tokio::time::sleep(self.waits.next_wait()).await;
            let is_known = is_relayed || had_a_path && is_long();
            if !is_known && !is_far(ways, &first.connection).await {
                continue;
            }

            ways.state().searches += 1;
            let (first, direct, config) = (first.clone(), self.direct.clone(), self.config.clone());
            let search = move || direct::to_the_host(&first, longer, &direct, config);
            if let Some(path) = on_a_thread(search).await
                && ways.adopt(path)
            {
                self.waits.it_is_there();
            }
        }
    }
}

/// Whether the two ends of `first` may have a shorter way that somebody would
/// notice: nothing that goes there and back in the time that this looks is
/// [near](Going::FAR). Has `ways` say more meanwhile, to be answered.
async fn is_far(ways: &Ways, first: &quinn::Connection) -> bool {
    let began = Instant::now();
    let mut least: Option<Duration> = None;
    while began.elapsed() < enough_to_tell(least) {
        if let Some(newest) = newest_round_trip(first) {
            if newest < Going::FAR {
                return false;
            }
            least = Some(least.map_or(newest, |least| least.min(newest)));
        }
        ways.say_now.notify_one();
        tokio::time::sleep(IN_A_ROW).await;
        ways.say_now.notify_one();
        tokio::time::sleep(BEAT_INTERVAL.saturating_sub(IN_A_ROW)).await;
    }
    true
}

/// How long a first way has to be looked at of which `least` is the least that
/// anything took there and back so far.
fn enough_to_tell(least: Option<Duration>) -> Duration {
    match least {
        // Until the last of several that left in that time is answered.
        Some(least) if least >= A_LONG_WAY => MEASURED.min(SEVERAL_BEATS + least),
        _ => MEASURED,
    }
}

/// The host's side, over `first` for as long as that lasts, and `ways` do. A
/// client is helped no more often than it has any reason to ask, and only
/// while the host knows it.
pub(super) async fn help_over(ways: Arc<Ways>, first: Searched, offer: Arc<Offer>) {
    let over = ways.until(State::is_over);
    tokio::select! {
        () = help(&ways, &first, &offer) => {}
        () = over => {}
        _ = first.connection.closed() => {}
    }
}

async fn help(ways: &Arc<Ways>, first: &Searched, offer: &Arc<Offer>) {
    while let Ok(streams) = first.connection.accept_bi().await {
        let next = tokio::time::Instant::now() + FIRST_WAIT;
        if let Some(number) = first.number_of(&streams.0) {
            ways.state().searches = number;
        }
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

/// How long to wait before each time that something is looked for which may be
/// found, and lost again.
#[derive(Debug)]
pub(super) struct Waits {
    next: Duration,
    /// Since when it is there, if it was found.
    found: Option<Instant>,
}

impl Waits {
    /// Those of a side that has not looked at all, or had what it looks for
    /// until now.
    pub(super) fn from_now() -> Self {
        Self {
            next: Duration::ZERO,
            found: None,
        }
    }

    /// Takes note that what was looked for was found.
    pub(super) fn it_is_there(&mut self) {
        self.found = Some(Instant::now());
    }

    pub(super) fn next_wait(&mut self) -> Duration {
        if self.found.take().is_some_and(|at| at.elapsed() >= LASTED) {
            *self = Self::from_now();
        }
        let wait = self.next;
        self.next = (wait * 2).clamp(FIRST_WAIT, LONGEST_WAIT);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_way_that_is_long_by_every_answer_is_told_sooner() {
        let enough = |least| enough_to_tell(Some(Duration::from_millis(least)));

        assert_eq!(enough_to_tell(None), MEASURED);
        assert_eq!(enough(99), MEASURED);
        assert_eq!(enough(270), Duration::from_millis(420));
        assert_eq!(enough(5_000), MEASURED);
    }

    #[test]
    fn a_client_that_finds_no_path_looks_less_and_less_often() {
        let mut waits = Waits::from_now();

        let seconds: Vec<u64> = (0..12).map(|_| waits.next_wait().as_secs()).collect();

        assert_eq!(seconds, [0, 1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
    }

    #[test]
    fn a_client_looks_at_once_after_a_path_that_lasted_and_not_after_another() {
        for (lasted, expected) in [
            (LASTED, [0, 1]),
            (LASTED.checked_sub(FIRST_WAIT).unwrap(), [2, 4]),
        ] {
            let mut waits = Waits::from_now();
            let _ = [waits.next_wait(), waits.next_wait()];
            waits.found = Some(Instant::now().checked_sub(lasted).unwrap());

            let seconds = [(); 2].map(|()| waits.next_wait().as_secs());

            assert_eq!(seconds, expected, "after {lasted:?}");
        }
    }
}
