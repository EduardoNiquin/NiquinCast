//! A UDP relay that carries a limited number of bytes per second.
//!
//! The loopback interface delivers instantly, so nothing ever queues on it.
//! Connecting through this relay gives a test what a real network has: a
//! link slower than the sender, and one that can stop carrying one way.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How often the relay checks whether it should stop.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Larger than any datagram QUIC sends.
const MAX_DATAGRAM: usize = 2_048;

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
    /// Starts a relay to `host` that carries `bytes_per_second` each way.
    pub(super) fn to(host: SocketAddr, bytes_per_second: u32) -> Self {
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
            bytes_per_second,
            stopped: Arc::clone(&stopped),
        };
        let inbound = Direction {
            from: towards_host,
            to: towards_clients,
            ..outbound.clone()
        };

        let deaf_clients = Arc::new(AtomicBool::new(false));
        let lost = Arc::clone(&deaf_clients);
        let from_host = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&from_host);
        let heard = Arc::clone(&client);
        thread::spawn(move || {
            outbound.relay(|datagram, sender, to| {
                *heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
                to.send(datagram)
            });
        });
        thread::spawn(move || {
            inbound.relay(|datagram, _, to| {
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
    bytes_per_second: u32,
    stopped: Arc<AtomicBool>,
}

impl Clone for Direction {
    fn clone(&self) -> Self {
        Self {
            from: self.from.try_clone().unwrap(),
            to: self.to.try_clone().unwrap(),
            bytes_per_second: self.bytes_per_second,
            stopped: Arc::clone(&self.stopped),
        }
    }
}

impl Direction {
    /// Forwards datagrams with `forward`, each one occupying the link for as
    /// long as its size takes at the link's speed. Datagrams that arrive
    /// meanwhile wait in the socket, and are dropped once it is full.
    fn relay(self, forward: impl Fn(&[u8], SocketAddr, &UdpSocket) -> std::io::Result<usize>) {
        let mut datagram = [0; MAX_DATAGRAM];
        let mut link_free_at = Instant::now();

        while !self.stopped.load(Ordering::Relaxed) {
            // A timeout, or a peer that went away: neither ends the relay.
            let Ok((len, sender)) = self.from.recv_from(&mut datagram) else {
                continue;
            };
            let _ = forward(&datagram[..len], sender, &self.to);

            let airtime =
                Duration::from_secs(1) * u32::try_from(len).unwrap() / self.bytes_per_second;
            link_free_at = link_free_at.max(Instant::now()) + airtime;
            thread::sleep(link_free_at.saturating_duration_since(Instant::now()));
        }
    }
}
