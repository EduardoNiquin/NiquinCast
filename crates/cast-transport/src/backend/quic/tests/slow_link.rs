//! A UDP relay that carries a limited number of bytes per second.
//!
//! The loopback interface delivers instantly, so nothing ever queues on it.
//! Connecting through this relay gives a test what a real network has: a
//! link slower than the sender, far away, that loses packets, and that can
//! stop carrying one way.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How often the relay checks whether it should stop.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Larger than any datagram QUIC sends.
const MAX_DATAGRAM: usize = 2_048;

/// What a link does to the datagrams it carries.
#[derive(Debug, Clone, Copy)]
pub(super) struct Conditions {
    /// What it carries each second, each way.
    pub(super) bytes_per_second: u32,
    /// How long a datagram takes from one end to the other, each way,
    /// besides the time the link spends carrying it.
    pub(super) delay: Duration,
    /// Loses one datagram in this many of those the host sends, if any.
    pub(super) lose_one_in: Option<NonZeroUsize>,
}

/// A datagram on its way, and when it reaches the other end.
struct InTransit {
    due: Instant,
    datagram: Vec<u8>,
    sender: SocketAddr,
}

/// Relays datagrams between clients and a host until dropped.
pub(super) struct SlowLink {
    address: SocketAddr,
    stopped: Arc<AtomicBool>,
    /// Set once nothing reaches the clients any more.
    deaf_clients: Arc<AtomicBool>,
    /// The size of every datagram the host sent, in order.
    from_host: Arc<Mutex<Vec<usize>>>,
}

impl SlowLink {
    /// Starts a relay to `host` that carries `bytes_per_second` each way,
    /// at once and without losing anything.
    pub(super) fn to(host: SocketAddr, bytes_per_second: u32) -> Self {
        Self::with(
            host,
            Conditions {
                bytes_per_second,
                delay: Duration::ZERO,
                lose_one_in: None,
            },
        )
    }

    /// Starts a relay to `host` in `conditions`.
    pub(super) fn with(host: SocketAddr, conditions: Conditions) -> Self {
        let towards_clients = socket();
        let towards_host = socket();
        towards_host.connect(host).unwrap();

        let address = towards_clients.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        // The relay serves one client: the last one heard from.
        let client = Arc::new(Mutex::new(None));

        let outbound = Direction {
            from: towards_clients.try_clone().unwrap(),
            to: towards_host.try_clone().unwrap(),
            conditions: Conditions {
                lose_one_in: None,
                ..conditions
            },
            stopped: Arc::clone(&stopped),
        };
        let inbound = Direction {
            from: towards_host,
            to: towards_clients,
            conditions,
            ..outbound.clone()
        };

        let deaf_clients = Arc::new(AtomicBool::new(false));
        let lost = Arc::clone(&deaf_clients);
        let from_host = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&from_host);
        let heard = Arc::clone(&client);
        thread::spawn(move || {
            outbound.relay(move |datagram, sender, to| {
                *heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
                to.send(datagram)
            });
        });
        thread::spawn(move || {
            inbound.relay(move |datagram, _, to| {
                seen.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(datagram.len());
                match *client.lock().unwrap_or_else(PoisonError::into_inner) {
                    Some(client) if !lost.load(Ordering::Relaxed) => to.send_to(datagram, client),
                    _ => Ok(0),
                }
            });
        });

        Self {
            address,
            stopped,
            deaf_clients,
            from_host,
        }
    }

    /// The address a client connects to instead of the host's.
    pub(super) fn address(&self) -> SocketAddr {
        self.address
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
    /// The size of every datagram the host has sent so far, in order.
    pub(super) fn datagrams_from_host(&self) -> Vec<usize> {
        let sizes = self.from_host.lock();
        sizes.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for SlowLink {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

fn socket() -> UdpSocket {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.set_read_timeout(Some(POLL_INTERVAL)).unwrap();
    socket
}

/// One way through the relay.
struct Direction {
    from: UdpSocket,
    to: UdpSocket,
    conditions: Conditions,
    stopped: Arc<AtomicBool>,
}

impl Clone for Direction {
    fn clone(&self) -> Self {
        Self {
            from: self.from.try_clone().unwrap(),
            to: self.to.try_clone().unwrap(),
            conditions: self.conditions,
            stopped: Arc::clone(&self.stopped),
        }
    }
}

impl Direction {
    /// Forwards datagrams with `forward`, each one occupying the link for as
    /// long as its size takes at the link's speed, and arriving its delay
    /// after it was taken. Datagrams that arrive meanwhile wait in the
    /// socket, and are dropped once it is full.
    fn relay(
        self,
        forward: impl Fn(&[u8], SocketAddr, &UdpSocket) -> std::io::Result<usize> + Send + 'static,
    ) {
        let Conditions {
            bytes_per_second,
            delay,
            lose_one_in,
        } = self.conditions;
        let (on_the_way, arriving) = mpsc::channel::<InTransit>();
        let to = self.to;
        // The delay is the same for every datagram, so they arrive in the
        // order they were taken.
        thread::spawn(move || {
            for datagram in arriving {
                thread::sleep(datagram.due.saturating_duration_since(Instant::now()));
                let _ = forward(&datagram.datagram, datagram.sender, &to);
            }
        });

        let mut datagram = [0; MAX_DATAGRAM];
        let mut link_free_at = Instant::now();
        let mut taken = 0_usize;
        while !self.stopped.load(Ordering::Relaxed) {
            // A timeout, or a peer that went away: neither ends the relay.
            let Ok((len, sender)) = self.from.recv_from(&mut datagram) else {
                continue;
            };
            taken += 1;
            let lost = lose_one_in.is_some_and(|one_in| taken.is_multiple_of(one_in.get()));
            if !lost {
                let in_transit = InTransit {
                    due: Instant::now() + delay,
                    datagram: datagram[..len].to_vec(),
                    sender,
                };
                if on_the_way.send(in_transit).is_err() {
                    return;
                }
            }

            let airtime = Duration::from_secs(1) * u32::try_from(len).unwrap() / bytes_per_second;
            link_free_at = link_free_at.max(Instant::now()) + airtime;
            thread::sleep(link_free_at.saturating_duration_since(Instant::now()));
        }
    }
}
