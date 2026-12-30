//! When the next frame may go, and what it waits for until then.
//!
//! The host takes a frame of its source as soon as there is one, and holds
//! it here until it may be encoded. A newer one takes its place meanwhile:
//! the one that goes is the newest there is once nothing stands in its way.
//! So whatever is to say when a frame is captured, for whoever is to see it,
//! says it here, by the moment from which on a frame may go.

use std::time::{Duration, Instant};

use super::report::WaitsFor;

/// How long the host sends nothing to a congested connection before it
/// sends a frame anyway.
///
/// A connection that stays congested may belong to a client that stopped
/// taking data. Only a send finds that out: the transport gives up on a
/// peer that takes nothing, and a frame that is held back asks nothing of
/// it.
const SKIPPING_PATIENCE: Duration = Duration::from_secs(2);

/// How long the host waits before it looks again at a connection that was
/// congested when a frame was ready to go.
const RETRY_INTERVAL: Duration = Duration::from_millis(5);

/// What stands in the way of the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shut {
    pub(super) waits_for: WaitsFor,
    /// When to look again. Nothing opens the way before.
    pub(super) until: Instant,
}

impl Shut {
    /// The next frame waits for `waits_for`, until `until` at the least.
    pub(super) const fn until(until: Instant, waits_for: WaitsFor) -> Self {
        Self { waits_for, until }
    }
}

/// From when on each of those that take a frame takes the next one. None
/// for one that takes it at any time.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Due {
    /// The encoder, which rests after it failed.
    pub(super) encoder: Option<Instant>,
    /// The client, which may decode no more than it said.
    pub(super) client: Option<Instant>,
}

/// What the next frame has to wait for at `now`, before it is encoded and
/// sent: until it is `due`, and until the connection has room for it, unless
/// it `is_congested` while no frame has gone for so long, `idle`, that one
/// goes anyway. None if it may go.
///
/// A picture sent again, a keyframe that is asked for, and a frame that
/// answers frames the client lacks, wait for the client too: the decoder has
/// to decode them as it does any frame.
pub(super) fn shut(
    now: Instant,
    due: Due,
    idle: Duration,
    is_congested: impl FnOnce() -> bool,
) -> Option<Shut> {
    let later = |due: Option<Instant>, waits_for| {
        let until = due.filter(|due| now < *due)?;
        Some(Shut::until(until, waits_for))
    };
    later(due.encoder, WaitsFor::Encoder)
        .or_else(|| later(due.client, WaitsFor::Client))
        .or_else(|| {
            (idle < SKIPPING_PATIENCE && is_congested())
                .then(|| Shut::until(now + RETRY_INTERVAL, WaitsFor::Connection))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const NONE: Duration = Duration::ZERO;

    #[test]
    fn a_frame_says_what_it_waits_for_and_until_when() {
        let now = Instant::now();
        let encoder = |after| Due {
            encoder: Some(now + after),
            client: Some(now + 7 * MS),
        };
        let client = |after| Due {
            client: Some(now + after),
            ..Due::default()
        };
        let congested = |due, idle| shut(now, due, idle, || true);
        let waits = |waits_for, after| Some(Shut::until(now + after, waits_for));

        assert_eq!(shut(now, client(NONE), NONE, || false), None);
        assert_eq!(
            congested(Due::default(), NONE),
            waits(WaitsFor::Connection, RETRY_INTERVAL)
        );
        assert_eq!(
            congested(client(9 * MS), NONE),
            waits(WaitsFor::Client, 9 * MS)
        );
        assert_eq!(
            congested(encoder(9 * MS), NONE),
            waits(WaitsFor::Encoder, 9 * MS)
        );
        assert_eq!(
            congested(encoder(NONE), NONE),
            waits(WaitsFor::Client, 7 * MS)
        );
        // One goes now and then, however little the connection carries. But
        // for the others there is no such hurry.
        assert_eq!(congested(Due::default(), SKIPPING_PATIENCE), None);
        assert_eq!(
            congested(client(9 * MS), SKIPPING_PATIENCE),
            waits(WaitsFor::Client, 9 * MS)
        );
    }
}
