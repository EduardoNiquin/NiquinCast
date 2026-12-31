//! The first way of a connection made again, once it is lost while there is
//! a direct path.
//!
//! The client connects to the address it was given once more. What it speaks
//! there has a name of its own, by which its host knows that it is no new
//! client: the first thing it says is which of the connections of the host it
//! belongs to, by a [key](Key) that only the two ends of that one can work
//! out. The host takes it for that connection alone, and only if it proves the
//! identity that the connection was begun with. See ADR 0091.

use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use cast_identity::Fingerprint;
use quinn::VarInt;
use tokio::runtime::Handle;
use tokio::time::timeout;

use super::super::config::HANDSHAKE_TIMEOUT;
use super::super::direct::{Offer, Searched, WORD_TIMEOUT};
use super::super::line::CLOSE_MOVED;
use super::super::{SERVER_NAME, tls};
use super::search::{self, Waits};
use super::{State, Ways, Which};

/// What the key of a connection is worked out for, as TLS wants to be told.
const LABEL: &[u8] = b"EXPORTER-niquincast-again";
const KEY_LEN: usize = 32;

/// Bytes of a [`Claim`].
const CLAIM_LEN: usize = KEY_LEN + 4;

/// What a host answers to a claim that it takes. It closes the connection on
/// any other.
pub(super) const TAKEN: [u8; 1] = [1];

/// What the two ends of a connection know of it and nobody else does: it comes
/// from the secrets of its first QUIC connection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key([u8; KEY_LEN]);

impl Key {
    /// That of the connection that began with `first`.
    pub(super) fn of(first: &quinn::Connection) -> Option<Self> {
        let mut key = [0; KEY_LEN];
        first.export_keying_material(&mut key, LABEL, &[]).ok()?;
        Some(Self(key))
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key")
    }
}

/// What a client says on a first way that it made again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Claim {
    /// Of the connection that it belongs to.
    pub(super) key: Key,
    /// The number of the last search for a direct path. The stream that this
    /// is said on counts as that one, and those after it go on from there.
    pub(super) searches: u32,
}

impl Claim {
    pub(super) fn write(self) -> [u8; CLAIM_LEN] {
        let mut bytes = [0; CLAIM_LEN];
        let (key, searches) = bytes.split_at_mut(KEY_LEN);
        key.copy_from_slice(&self.key.0);
        searches.copy_from_slice(&self.searches.to_le_bytes());
        bytes
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; CLAIM_LEN] = bytes.try_into().ok()?;
        let (key, searches) = bytes.split_first_chunk()?;
        Some(Self {
            key: Key(*key),
            searches: u32::from_le_bytes(*searches.first_chunk()?),
        })
    }

    /// The searches that go on over `connection`, on which this was said.
    pub(super) fn go_on_over(self, connection: quinn::Connection) -> Option<Searched> {
        Some(Searched {
            connection,
            before: self.searches.checked_sub(1)?,
        })
    }
}

/// How a client makes the first way of its connection again.
#[derive(Debug)]
pub(in super::super) struct Again {
    quic: quinn::Endpoint,
    address: SocketAddr,
    config: quinn::ClientConfig,
    key: Key,
    waits: Waits,
}

impl Again {
    /// For a connection that began with `first`, on `quic`, to the host at
    /// `address`, which is connected to with `config`.
    pub(in super::super) fn for_one_that_began(
        first: &quinn::Connection,
        quic: quinn::Endpoint,
        address: SocketAddr,
        config: quinn::ClientConfig,
    ) -> Option<Self> {
        Some(Self {
            quic,
            address,
            config,
            key: Key::of(first)?,
            waits: Waits::from_now(),
        })
    }

    /// Waits until `ways` have lost their first way and go on by a direct path,
    /// and makes it again, as often as it takes.
    pub(super) async fn begin(&mut self, ways: &Arc<Ways>) -> Searched {
        ways.until(|state| state.has_lost_its_first_way().then_some(()))
            .await;
        loop {
            tokio::time::sleep(self.waits.next_wait()).await;
            let claim = Claim {
                key: self.key,
                searches: ways.state().searches,
            };
            if let Some(connection) = self.claimed(claim).await
                && let Some(first) = claim.go_on_over(connection.clone())
                && ways.begin_again(connection, claim)
            {
                self.waits.it_is_there();
                return first;
            }
            tracing::debug!("the first way could not be made again");
        }
    }

    /// Another connection to the host, which has taken the `claim` on it.
    async fn claimed(&self, claim: Claim) -> Option<quinn::Connection> {
        let config = self.config.clone();
        let connecting = self.quic.connect_with(config, self.address, SERVER_NAME);
        let connection = timeout(HANDSHAKE_TIMEOUT, connecting.ok()?).await.ok()?;
        let connection = connection.ok()?;
        let answered = timeout(WORD_TIMEOUT, async {
            let (mut send, mut receive) = connection.open_bi().await.ok()?;
            send.write_all(&claim.write()).await.ok()?;
            send.finish().ok()?;
            receive.read_to_end(TAKEN.len()).await.ok()
        });
        let answer = answered.await.ok().flatten();
        (answer.as_deref() == Some(&TAKEN)).then_some(connection)
    }
}

/// The connections of a host whose clients may make their first way again, for
/// as long as it listens.
#[derive(Debug, Clone, Default)]
pub(in super::super) struct Streams(Arc<Mutex<Vec<Stream>>>);

#[derive(Debug)]
struct Stream {
    client: Fingerprint,
    key: Key,
    ways: Weak<Ways>,
}

impl Streams {
    /// Adds `ways`, which began with `first`, for as long as they last.
    pub(super) fn enter(&self, ways: &Arc<Ways>, first: &quinn::Connection) {
        let (Some(client), Some(key)) = (tls::proved_by(first), Key::of(first)) else {
            return;
        };
        let mut streams = self.lock();
        streams.retain(|stream| stream.ways.strong_count() > 0);
        streams.push(Stream {
            client,
            key,
            ways: Arc::downgrade(ways),
        });
    }

    /// Goes on with `connection`, by which a client is back, if that says which
    /// of these it belongs to and the `offer` is still for it. Closes it if not.
    pub(in super::super) async fn take_back(
        &self,
        connection: quinn::Connection,
        offer: Arc<Offer>,
    ) {
        // For what it says now, and for one search at a time afterwards.
        connection.set_max_concurrent_bi_streams(VarInt::from_u32(1));
        let taken = timeout(WORD_TIMEOUT, self.taken(&connection, &offer)).await;
        if let Ok(Some((ways, first))) = taken {
            tokio::spawn(search::help_over(ways, first, offer));
        } else {
            tracing::debug!("a first way that was made again belongs to no connection");
            connection.close(CLOSE_MOVED, b"it belongs to no connection");
        }
    }

    async fn taken(
        &self,
        connection: &quinn::Connection,
        offer: &Arc<Offer>,
    ) -> Option<(Arc<Ways>, Searched)> {
        let (mut send, mut receive) = connection.accept_bi().await.ok()?;
        let said = receive.read_to_end(CLAIM_LEN).await.ok()?;
        let claim = Claim::read(&said)?;
        let ways = self.of(tls::proved_by(connection)?, claim.key)?;
        // It may have been forgotten meanwhile. Whoever knows may have to look
        // into a file, which nothing on a runtime may wait for.
        let known = {
            let (offer, connection) = (Arc::clone(offer), connection.clone());
            tokio::task::spawn_blocking(move || offer.is_for(&connection))
        };
        if !known.await.ok()? {
            return None;
        }
        let first = claim.go_on_over(connection.clone())?;
        if !ways.begin_again(connection.clone(), claim) {
            return None;
        }
        // One that cannot be told is gone, which whoever reads finds out.
        let _ = send.write_all(&TAKEN).await;
        let _ = send.finish();
        Some((ways, first))
    }

    fn of(&self, client: Fingerprint, key: Key) -> Option<Arc<Ways>> {
        let streams = self.lock();
        let mut all = streams.iter();
        let stream = all.find(|stream| stream.client == client && stream.key == key)?;
        stream.ways.upgrade()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Stream>> {
        // Every change leaves it consistent, so it is usable even if a thread
        // panicked while holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Ways {
    /// Goes on with `connection` as the first way, in place of the one before
    /// it, unless the whole connection has ended or the `claim` on it counts
    /// fewer searches than there were. Returns whether it does. Has to be
    /// called on the runtime that drives `connection`.
    pub(super) fn begin_again(
        self: &Arc<Self>,
        connection: quinn::Connection,
        claim: Claim,
    ) -> bool {
        let mut state = self.state();
        // A path that is found has a number that none before it had.
        if state.ended.is_some() || claim.searches < state.searches {
            return false;
        }
        state.firsts += 1;
        state.searches = claim.searches;
        let which = Which::First(state.firsts);
        let way = self.open(which, connection, &Handle::current(), None);
        let before = state.first.replace(Arc::new(way));
        drop(state);
        self.tell();
        // The client was sooner to notice that it is gone.
        if let Some(before) = before {
            before.leave();
        }
        tracing::info!("the first way is there again");
        true
    }
}

impl State {
    /// Whether the connection goes on by a direct path alone.
    fn has_lost_its_first_way(&self) -> bool {
        let is_lost = |first: &Arc<super::Way>| first.is_read_out();
        self.direct.is_some() && self.first.as_ref().is_some_and(is_lost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_reads_back_as_it_was_written_and_nothing_else_is_one() {
        let claim = Claim {
            key: Key([7; KEY_LEN]),
            searches: 0x0102_0304,
        };

        let written = claim.write();

        assert_eq!(written[..KEY_LEN], [7; KEY_LEN]);
        assert_eq!(written[KEY_LEN..], [4, 3, 2, 1]);
        assert_eq!(Claim::read(&written), Some(claim));
        assert_eq!(Claim::read(&written[1..]), None);
        assert_eq!(Claim::read(&[]), None);
    }
}
