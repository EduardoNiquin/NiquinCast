//! A UDP path between two machines, opened from both ends at once.
//!
//! A router lets in what answers something it let out. When both sides
//! send to each other's public address, each router takes the packets of
//! the other side for answers. What they send are the connectivity checks
//! of ICE, and that matters beyond the routers: a network may carry a
//! session that begins with them by a shorter way than it does QUIC's
//! (ADR 0043).

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use ring::rand::{SecureRandom, SystemRandom};
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::{Instant, Interval, MissedTickBehavior, interval, timeout, timeout_at};

use super::stun::{Message, Transaction, is_stun};
use crate::backend::quic::socket::{Buffers, Drops, Sizes, Socket};

/// Between two checks of a path: often enough that one or two lost at the
/// start cost little, for a second or two of small packets.
const CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// How long a session of a path that nobody uses any more goes on, counted from
/// its first check. A network that learns what a session is while it lasts has
/// to see enough of one, and only the sessions that begin after that go the
/// short way.
const SESSION: Duration = Duration::from_secs(1);

/// Checks whose answers are still told apart: those of a few seconds.
const REMEMBERED_CHECKS: usize = 64;

/// How long a server is given to say this side's public address, each time
/// it is asked.
const SERVER_TIMEOUT: Duration = Duration::from_millis(400);

/// How many times a server is asked.
const SERVER_ATTEMPTS: usize = 3;

/// Room for any datagram of either protocol: QUIC's are the least it may
/// send, on a path nobody has measured.
const LARGEST_DATAGRAM: usize = 2_048;

/// What showed that the path works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Heard {
    /// The peer answered a check, which took this long there and back.
    Answer(Duration),
    /// The peer sent something other than a check: it has begun to speak
    /// QUIC, and its packet is still in the socket.
    Quic,
}

/// One end of a path that is being opened.
#[derive(Debug)]
pub(super) struct Path {
    socket: UdpSocket,
    buffers: Buffers,
    drops: Drops,
    checks: Interval,
    /// The last checks sent and when, oldest first.
    sent: VecDeque<(Transaction, Instant)>,
    /// When the first was.
    began: Option<Instant>,
}

impl Path {
    /// Opens a socket on `port` of every interface, or on any port if that
    /// one is taken. Has to be called inside a runtime.
    pub(super) fn from_port(port: u16) -> io::Result<Self> {
        let on = |port| Socket::bind((Ipv4Addr::UNSPECIFIED, port).into(), Sizes::WANTED);
        let Socket {
            udp,
            buffers,
            drops,
        } = on(port).or_else(|_| on(0))?;
        udp.set_nonblocking(true)?;
        let mut checks = interval(CHECK_INTERVAL);
        checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Ok(Self {
            socket: UdpSocket::from_std(udp)?,
            buffers,
            drops,
            checks,
            sent: VecDeque::new(),
            began: None,
        })
    }

    /// The port this end is on.
    #[cfg(test)]
    pub(super) fn port(&self) -> u16 {
        self.socket
            .local_addr()
            .expect("the socket is bound")
            .port()
    }

    /// The address at which the internet sees this end, as the first of
    /// `servers` that answers says.
    pub(super) async fn public_address(&self, servers: &[String]) -> Option<SocketAddrV4> {
        for server in servers {
            let resolved = timeout(SERVER_TIMEOUT * 2, lookup_host(server.as_str())).await;
            let Ok(Ok(mut addresses)) = resolved else {
                tracing::debug!(server, "a STUN server could not be resolved");
                continue;
            };
            let Some(address) = addresses.find(SocketAddr::is_ipv4) else {
                continue;
            };
            for _ in 0..SERVER_ATTEMPTS {
                let transaction = transaction()?;
                let request = Message::Request(transaction).write();
                if self.socket.send_to(&request, address).await.is_err() {
                    break;
                }
                let answer = self.answer_to(transaction, address);
                if let Ok(public) = timeout(SERVER_TIMEOUT, answer).await {
                    return Some(public);
                }
            }
            tracing::debug!(server, "a STUN server did not answer");
        }
        None
    }

    async fn answer_to(&self, asked: Transaction, server: SocketAddr) -> SocketAddrV4 {
        let mut buffer = [0; LARGEST_DATAGRAM];
        loop {
            // An error here is about something sent before, to an address
            // where nobody listened.
            let Ok((len, from)) = self.socket.recv_from(&mut buffer).await else {
                continue;
            };
            if let Some(Message::Answer(transaction, public)) = Message::read(&buffer[..len])
                && transaction == asked
                && from == server
            {
                return public;
            }
        }
    }

    /// Checks the path to `peer` and answers its checks, until something
    /// shows that it works. Nothing of what others send counts.
    ///
    /// May be dropped and called again: nothing heard is forgotten.
    pub(super) async fn hear(&mut self, peer: SocketAddrV4) -> Heard {
        let peer = SocketAddr::V4(peer);
        let mut buffer = [0; LARGEST_DATAGRAM];
        loop {
            tokio::select! {
                _ = self.checks.tick() => self.check(peer).await,
                // Looked at before it is taken: what is not for this end
                // has to be there still when QUIC gets the socket.
                looked = self.socket.peek_from(&mut buffer) => {
                    let Ok((len, from)) = looked else {
                        // Windows says here that nobody listened where
                        // something was sent before, and says it again
                        // until it is taken.
                        self.take();
                        continue;
                    };
                    let datagram = &buffer[..len];
                    if from == peer && !is_stun(datagram) {
                        return Heard::Quic;
                    }
                    let message = Message::read(datagram);
                    self.take();
                    if from != peer {
                        continue;
                    }
                    match message {
                        Some(Message::Request(transaction)) => {
                            self.answer(transaction, peer).await;
                        }
                        Some(Message::Answer(transaction, _)) => {
                            if let Some(round_trip) = self.round_trip_of(transaction) {
                                return Heard::Answer(round_trip);
                            }
                        }
                        None => {}
                    }
                }
            }
        }
    }

    /// Goes on checking the path to `peer`, of which nothing is expected any
    /// more, until its [`SESSION`] has lasted long enough.
    pub(super) async fn last_out(mut self, peer: SocketAddrV4) {
        let Some(began) = self.began else { return };
        let _ = timeout_at(began + SESSION, async {
            loop {
                self.checks.tick().await;
                self.check(peer.into()).await;
            }
        })
        .await;
    }

    /// The socket, for QUIC to take over.
    pub(super) fn into_socket(self) -> io::Result<Socket> {
        Ok(Socket {
            udp: self.socket.into_std()?,
            buffers: self.buffers,
            drops: self.drops,
        })
    }

    /// Takes from the socket what was looked at.
    fn take(&self) {
        let _ = self.socket.try_recv_from(&mut [0; LARGEST_DATAGRAM]);
    }

    async fn check(&mut self, peer: SocketAddr) {
        let Some(transaction) = transaction() else {
            return;
        };
        if self.sent.len() >= REMEMBERED_CHECKS {
            self.sent.pop_front();
        }
        let now = Instant::now();
        self.began.get_or_insert(now);
        self.sent.push_back((transaction, now));
        self.send(Message::Request(transaction), peer).await;
    }

    async fn answer(&self, transaction: Transaction, peer: SocketAddr) {
        if let SocketAddr::V4(from) = peer {
            self.send(Message::Answer(transaction, from), peer).await;
        }
    }

    async fn send(&self, message: Message, peer: SocketAddr) {
        // One that cannot be sent is one that is lost: the next may not be.
        if let Err(error) = self.socket.send_to(&message.write(), peer).await {
            tracing::debug!(%error, %peer, "a check of a path could not be sent");
        }
    }

    fn round_trip_of(&self, answered: Transaction) -> Option<Duration> {
        self.sent
            .iter()
            .find(|(transaction, _)| *transaction == answered)
            .map(|(_, sent)| sent.elapsed())
    }
}

/// A name for a request that nobody who did not see it can guess.
fn transaction() -> Option<Transaction> {
    let mut transaction = Transaction::default();
    SystemRandom::new().fill(&mut transaction).ok()?;
    Some(transaction)
}
