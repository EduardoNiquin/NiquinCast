//! A link that carries a limited number of bytes per second, in front of a
//! host.
//!
//! The loopback interface delivers instantly, so nothing ever queues on it.
//! Connecting through a relay of `cast-impair` gives a test what a real
//! network has: a link slower than the sender, far away, that loses
//! packets, and that can stop carrying one way.

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub(super) use cast_impair::{Conditions, Loss, Totals};
use cast_impair::{Relay, Way};

/// What may wait for the link each way while it is busy: about what a
/// socket of Linux holds of the packets of QUIC, which is where they waited
/// before the relay had a queue of its own.
pub(super) const QUEUE_BYTES: usize = 128 * 1024;
/// How many of the sizes of the host's datagrams are kept.
const RECORDED: usize = 1_000;
/// The least size of a datagram of the host that [`SlowLink::lose`]
/// counts: one that carries a fragment of a message of a kilobyte or more,
/// and none that only acknowledges.
const COUNTED: usize = 1_000;

/// Relays datagrams between clients and a host until dropped.
pub(super) struct SlowLink {
    relay: Relay,
    /// Set once nothing reaches the clients any more.
    deaf_clients: Arc<AtomicBool>,
    /// The size of every datagram the host sent, in order, up to
    /// [`RECORDED`] of them.
    from_host: Arc<Mutex<Vec<usize>>>,
    /// The places of the datagrams of the host to lose, counted among
    /// those of [`COUNTED`] bytes or more, and how many were counted.
    losses: Arc<Mutex<(Vec<usize>, usize)>>,
    /// How many datagrams of [`COUNTED`] bytes or more the host sent.
    fragments: Arc<AtomicUsize>,
    /// Set to lose the next datagram for the host.
    lose_next_to_host: Arc<AtomicBool>,
}

impl SlowLink {
    /// Starts a relay to `host` that carries `bytes_per_second` each way,
    /// at once and without losing anything.
    pub(super) fn to(host: SocketAddr, bytes_per_second: u32) -> Self {
        Self::with(
            host,
            Conditions {
                bytes_per_second: NonZeroU32::new(bytes_per_second).unwrap(),
                delay: Duration::ZERO,
                queue_bytes: QUEUE_BYTES,
                loss: None,
            },
        )
    }

    /// Starts a relay to `host` in `conditions`.
    pub(super) fn with(host: SocketAddr, conditions: Conditions) -> Self {
        let deaf_clients = Arc::new(AtomicBool::new(false));
        let from_host = Arc::new(Mutex::new(Vec::new()));
        let losses = Arc::new(Mutex::new((Vec::new(), 0)));
        let fragments = Arc::new(AtomicUsize::new(0));
        let lose_next_to_host = Arc::new(AtomicBool::new(false));
        let filter = {
            let lose_next_to_host = Arc::clone(&lose_next_to_host);
            let deaf_clients = Arc::clone(&deaf_clients);
            let from_host = Arc::clone(&from_host);
            let losses = Arc::clone(&losses);
            let fragments = Arc::clone(&fragments);
            move |way, datagram: &[u8]| {
                if way == Way::ToHost {
                    return !lose_next_to_host.swap(false, Ordering::Relaxed);
                }
                if datagram.len() >= COUNTED {
                    fragments.fetch_add(1, Ordering::Relaxed);
                }
                let mut sizes = from_host.lock().unwrap_or_else(PoisonError::into_inner);
                if sizes.len() < RECORDED {
                    sizes.push(datagram.len());
                }
                let mut losses = losses.lock().unwrap_or_else(PoisonError::into_inner);
                let (places, counted) = &mut *losses;
                if datagram.len() >= COUNTED {
                    let lost = places.contains(counted);
                    *counted += 1;
                    if lost {
                        return false;
                    }
                }
                !deaf_clients.load(Ordering::Relaxed)
            }
        };
        let localhost = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let relay = Relay::filtered(localhost, host, conditions, filter).unwrap();

        Self {
            relay,
            deaf_clients,
            from_host,
            losses,
            fragments,
            lose_next_to_host,
        }
    }

    /// The address a client connects to instead of the host's.
    pub(super) fn address(&self) -> SocketAddr {
        self.relay.address()
    }
}

impl SlowLink {
    /// From now on nothing the host sends reaches a client, while the host
    /// still hears them: to the host, a client that stops acknowledging.
    pub(super) fn stop_carrying_to_clients(&self) {
        self.deaf_clients.store(true, Ordering::Relaxed);
    }
}

impl SlowLink {
    /// From now on, loses the datagrams of the host at `places`, counted
    /// from 0 among those of a kilobyte or more that it sends from now on.
    pub(super) fn lose(&self, places: &[usize]) {
        let mut losses = self.losses.lock().unwrap_or_else(PoisonError::into_inner);
        *losses = (places.to_vec(), 0);
    }
}

impl SlowLink {
    /// Loses the next datagram a client sends, as an acknowledgement on its
    /// way to the host.
    pub(super) fn lose_next_to_host(&self) {
        self.lose_next_to_host.store(true, Ordering::Relaxed);
    }

    /// Whether it was lost by now.
    pub(super) fn has_lost_to_host(&self) -> bool {
        !self.lose_next_to_host.load(Ordering::Relaxed)
    }
}

impl SlowLink {
    /// Bytes of the host's datagrams that have left the link for a client
    /// so far. While any wait for the link, or are on their way through
    /// it, this goes on growing.
    pub(super) fn carried_to_clients(&self) -> u64 {
        self.totals().to_client.forwarded_bytes
    }

    /// What the relay has done so far.
    pub(super) fn totals(&self) -> Totals {
        self.relay.totals()
    }
}

impl SlowLink {
    /// The size of every datagram the host has sent so far, in order.
    pub(super) fn datagrams_from_host(&self) -> Vec<usize> {
        let sizes = self.from_host.lock();
        sizes.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// How many datagrams of a kilobyte or more the host has sent so far:
    /// those that carry a fragment of a message of a kilobyte or more.
    pub(super) fn fragments_from_host(&self) -> usize {
        self.fragments.load(Ordering::Relaxed)
    }
}
