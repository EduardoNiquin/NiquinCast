//! A relay between the clients that reach it and one host.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::conditions::{Conditions, Link};
use crate::lane::{Client, Exit, Lane, POLL_INTERVAL};
use crate::report::{Counters, Totals};

/// How often a relay that serves says what its link did.
const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// What decides, as each datagram reaches the relay, whether it is carried
/// at all. One it refuses is not counted: to the link it never came.
pub(crate) type Filter = dyn Fn(Way, &[u8]) -> bool + Send + Sync;

/// A UDP relay that carries datagrams between a client and a host as a
/// chosen [`Link`] would, until it is dropped.
///
/// A client sends to the [`address`](Self::address) of the relay instead
/// of to the host's, and the host sees the relay as its client. The relay
/// serves one client: the last one it heard from, which is where it sends
/// what the host says.
#[derive(Debug)]
pub struct Relay {
    address: SocketAddr,
    /// What the link carries each second, each way: the rate of the
    /// conditions it started in, until it is set to another.
    rate: Arc<AtomicU32>,
    stopped: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    to_host: Arc<Counters>,
    to_client: Arc<Counters>,
}

/// What sets the rate of a relay's link from another thread, for as long
/// as the relay runs: a link that gets narrower or wider while a stream
/// crosses it.
#[derive(Debug, Clone)]
pub struct Dial {
    rate: Arc<AtomicU32>,
}

impl Dial {
    /// From now on, the link carries `bytes_per_second` each way, as
    /// [`Relay::set_rate`] says.
    pub fn set_rate(&self, bytes_per_second: NonZeroU32) {
        self.rate.store(bytes_per_second.get(), Ordering::Relaxed);
    }
}

/// The two ways through a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// From the client to the host.
    ToHost,
    /// From the host to the client.
    ToClient,
}

/// A relay could not start.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    /// The address to listen on, or one to reach the host from, cannot be
    /// had.
    #[error("could not bind {address}")]
    Bind {
        /// The address that was refused.
        address: SocketAddr,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The host's address cannot be reached from this machine.
    #[error("could not reach {address}")]
    Reach {
        /// The address of the host.
        address: SocketAddr,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The system refused something a relay needs: a setting of a socket,
    /// or a thread.
    #[error("the system refused what a relay needs")]
    System(#[source] io::Error),
}

impl Relay {
    /// Starts a relay that listens on `listen` and carries what it receives
    /// to `host`, and back, as `link` would: [`Conditions`] alone, or a
    /// [`Link`] made worse still.
    ///
    /// # Errors
    ///
    /// Returns a [`RelayError`] when `listen` cannot be bound, `host`
    /// cannot be reached, or the system does not give the relay what it
    /// needs.
    pub fn start(
        listen: SocketAddr,
        host: SocketAddr,
        link: impl Into<Link>,
    ) -> Result<Self, RelayError> {
        Self::filtered(listen, host, link, |_, _| true)
    }

    /// Like [`start`](Self::start), carrying only the datagrams `filter`
    /// accepts. It sees each one as it reaches the relay, and one it
    /// refuses is neither carried nor counted.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start).
    pub fn filtered(
        listen: SocketAddr,
        host: SocketAddr,
        link: impl Into<Link>,
        filter: impl Fn(Way, &[u8]) -> bool + Send + Sync + 'static,
    ) -> Result<Self, RelayError> {
        let Link {
            conditions,
            loss_to_host,
            jitter,
        } = link.into();
        let towards_clients = bind(listen)?;
        let towards_host = bind(nearest_to(host))?;
        towards_host
            .connect(host)
            .map_err(|source| RelayError::Reach {
                address: host,
                source,
            })?;
        let address = towards_clients.local_addr().map_err(RelayError::System)?;

        // Dropped on an error below, which stops the lanes already started.
        let mut relay = Self {
            address,
            rate: Arc::new(AtomicU32::new(conditions.bytes_per_second.get())),
            stopped: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
            to_host: Arc::default(),
            to_client: Arc::default(),
        };
        let client = Arc::new(Client::default());
        let filter: Arc<Filter> = Arc::new(filter);
        let to_host = Lane {
            way: Way::ToHost,
            conditions: Conditions {
                loss: loss_to_host,
                ..conditions
            },
            jitter,
            rate: Arc::clone(&relay.rate),
            entrance: try_clone(&towards_clients)?,
            exit: Exit::Host(try_clone(&towards_host)?),
            client: Arc::clone(&client),
            filter: Arc::clone(&filter),
            counters: Arc::clone(&relay.to_host),
            stopped: Arc::clone(&relay.stopped),
        };
        let to_client = Lane {
            way: Way::ToClient,
            conditions,
            jitter,
            rate: Arc::clone(&relay.rate),
            entrance: towards_host,
            exit: Exit::Client(towards_clients),
            client,
            filter,
            counters: Arc::clone(&relay.to_client),
            stopped: Arc::clone(&relay.stopped),
        };
        for lane in [to_host, to_client] {
            lane.start(&mut relay.threads).map_err(RelayError::System)?;
        }
        Ok(relay)
    }

    /// The address a client sends to instead of the host's.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// From now on, the link carries `bytes_per_second` each way, as a
    /// link that got narrower or wider would. A datagram the link has taken
    /// already holds it for as long as the rate it was taken at made it.
    pub fn set_rate(&self, bytes_per_second: NonZeroU32) {
        self.dial().set_rate(bytes_per_second);
    }

    /// What sets the rate of the link from another thread, while the relay
    /// [serves](Self::serve).
    #[must_use]
    pub fn dial(&self) -> Dial {
        Dial {
            rate: Arc::clone(&self.rate),
        }
    }

    /// What the relay has done so far.
    #[must_use]
    pub fn totals(&self) -> Totals {
        Totals {
            to_host: self.to_host.read(),
            to_client: self.to_client.read(),
        }
    }

    /// Relays until `stop` receives or is disconnected, saying once a
    /// second what the link did, and at the end what it did in all, which
    /// it returns.
    #[must_use = "what the relay did, which it has already said"]
    pub fn serve(mut self, stop: &Receiver<()>) -> Totals {
        let mut reported = Totals::default();
        let mut window_started = Instant::now();
        while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(REPORT_INTERVAL) {
            let totals = self.totals();
            let window = totals.since(&reported);
            // A link that carries nothing has nothing to say.
            if !window.is_empty() {
                window.publish_window(window_started.elapsed());
            }
            reported = totals;
            window_started = Instant::now();
        }

        self.stop();
        let totals = self.totals();
        totals.publish_totals();
        totals
    }

    /// Stops every lane and waits for its threads, which look at the
    /// signal at least every [`POLL_INTERVAL`].
    fn stop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            // A thread that panicked has been reported by the panic hook.
            let _ = thread.join();
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Way {
    /// How the way is named in the log and in metrics.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ToHost => "to_host",
            Self::ToClient => "to_client",
        }
    }
}

/// A socket bound to `address`, that gives up receiving often enough for
/// its thread to see a request to stop.
fn bind(address: SocketAddr) -> Result<UdpSocket, RelayError> {
    let bind_error = |source| RelayError::Bind { address, source };
    let socket = UdpSocket::bind(address).map_err(bind_error)?;
    socket
        .set_read_timeout(Some(POLL_INTERVAL))
        .map_err(RelayError::System)?;
    Ok(socket)
}

/// Where the socket towards `host` is bound: on the loopback interface for
/// a host on this machine, so that no other machine can reach it, and on
/// every interface otherwise. The system picks the port.
fn nearest_to(host: SocketAddr) -> SocketAddr {
    let ip = match (host.ip().is_loopback(), host.ip()) {
        (true, ip) => ip,
        (false, IpAddr::V4(_)) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        (false, IpAddr::V6(_)) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    SocketAddr::new(ip, 0)
}

fn try_clone(socket: &UdpSocket) -> Result<UdpSocket, RelayError> {
    socket.try_clone().map_err(RelayError::System)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dial_sets_the_rate_of_the_link_it_came_from() {
        let localhost = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let conditions = Conditions {
            bytes_per_second: NonZeroU32::new(1_000).unwrap(),
            delay: Duration::ZERO,
            queue_bytes: 0,
            loss: None,
        };
        let host = UdpSocket::bind(localhost).unwrap();
        let relay = Relay::start(localhost, host.local_addr().unwrap(), conditions).unwrap();
        let dial = relay.dial();

        dial.set_rate(NonZeroU32::new(2_000).unwrap());

        assert_eq!(relay.rate.load(Ordering::Relaxed), 2_000);
    }

    #[test]
    fn a_host_on_this_machine_is_reached_from_its_loopback_address() {
        let local: SocketAddr = "127.0.0.1:47800".parse().unwrap();
        let distant: SocketAddr = "192.0.2.7:47800".parse().unwrap();
        let distant_v6: SocketAddr = "[2001:db8::7]:47800".parse().unwrap();

        assert_eq!(nearest_to(local), "127.0.0.1:0".parse().unwrap());
        assert_eq!(nearest_to(distant), "0.0.0.0:0".parse().unwrap());
        assert_eq!(nearest_to(distant_v6), "[::]:0".parse().unwrap());
    }
}
