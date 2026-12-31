//! An internet inside this machine, with a network in front of one side
//! that lets through only what it has learned.
//!
//! A socket that asks the STUN server of its side where it is seen is given
//! an address of its own there. What another such socket sends to that
//! address arrives as if from the address of that other, as through the
//! routers of both.

use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;

use super::{LOCALHOST, stun_server_that_says};

/// A side of the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Host,
    Client,
}

/// A socket, and where the others see it.
#[derive(Clone)]
struct Seen {
    side: Side,
    socket: SocketAddrV4,
    at: SocketAddrV4,
    outside: Arc<UdpSocket>,
}

/// What is known of the sockets and of what they sent.
#[derive(Default)]
struct Known {
    sockets: Vec<Seen>,
    /// The side with the network that learns, if one has.
    learning: Option<Side>,
    /// How many packets of a session it has to see for that.
    sees: usize,
    sessions: Vec<Session>,
}

/// What a socket of the side with that network sends to one address.
struct Session {
    from: SocketAddrV4,
    to: SocketAddrV4,
    packets: usize,
    /// Whether the network had learned of that address when it began.
    is_short: bool,
}

impl Known {
    /// Whether what `from` sends to `to` arrives. The network that learns
    /// sends the sessions to an address and port the long way that begin before
    /// it has learned of that, for as long as they last, and nothing of them
    /// arrives, nor what answers them. It lets in what answers the others, and
    /// nothing else.
    fn lets_through(&mut self, from: &Seen, to: &Seen) -> bool {
        if self.learning == Some(from.side) {
            self.sent(from.socket, to.at)
        } else if self.learning == Some(to.side) {
            let answered = |one: &Session| (one.from, one.to) == (to.socket, from.at);
            let mut sessions = self.sessions.iter();
            sessions.any(|one| answered(one) && one.is_short)
        } else {
            true
        }
    }

    /// Takes note of a packet, and says whether it goes the short way.
    fn sent(&mut self, from: SocketAddrV4, to: SocketAddrV4) -> bool {
        let known = |one: &Session| (one.from, one.to) == (from, to);
        if let Some(session) = self.sessions.iter_mut().find(|one| known(one)) {
            session.packets += 1;
            return session.is_short;
        }
        let mut before = self.sessions.iter().filter(|one| one.to == to);
        let is_short = before.any(|one| one.packets >= self.sees);
        self.sessions.push(Session {
            from,
            to,
            packets: 1,
            is_short,
        });
        is_short
    }
}

#[derive(Clone, Default)]
pub(super) struct Internet(Arc<Mutex<Known>>);

impl Internet {
    /// An internet with a network in front of `side` that learns of an address
    /// from a session of which it `sees` so many packets.
    pub(super) fn learning_in_front_of(side: Side, sees: usize) -> Self {
        let internet = Self::default();
        {
            let mut known = internet.0.lock().unwrap();
            known.learning = Some(side);
            known.sees = sees;
        }
        internet
    }

    /// How many sockets of `side` have asked where they are seen.
    pub(super) fn sockets_of(&self, side: Side) -> usize {
        let known = self.0.lock().unwrap();
        known
            .sockets
            .iter()
            .filter(|seen| seen.side == side)
            .count()
    }

    /// A STUN server for the sockets of `side`.
    pub(super) fn server_for(&self, side: Side) -> String {
        let internet = self.clone();
        stun_server_that_says(move |socket| internet.address_of(socket, side))
    }

    fn address_of(&self, socket: SocketAddrV4, side: Side) -> SocketAddrV4 {
        let mut known = self.0.lock().unwrap();
        if let Some(seen) = known.sockets.iter().find(|seen| seen.socket == socket) {
            return seen.at;
        }
        let outside = Arc::new(UdpSocket::bind(LOCALHOST).unwrap());
        let SocketAddr::V4(at) = outside.local_addr().unwrap() else {
            unreachable!("every address here is of IPv4");
        };
        let seen = Seen {
            side,
            socket,
            at,
            outside,
        };
        known.sockets.push(seen.clone());
        let internet = self.clone();
        // It ends with the tests: nothing waits for it.
        thread::spawn(move || internet.carry_to(&seen));
        at
    }

    /// Hands `to` what the others send it.
    fn carry_to(&self, to: &Seen) {
        let mut buffer = [0; 2_048];
        loop {
            // On Windows an error says that what was sent found nobody.
            let Ok((len, SocketAddr::V4(from))) = to.outside.recv_from(&mut buffer) else {
                continue;
            };
            let mut known = self.0.lock().unwrap();
            let from = known.sockets.iter().find(|seen| seen.socket == from);
            if let Some(from) = from.cloned()
                && known.lets_through(&from, to)
            {
                let _ = from.outside.send_to(&buffer[..len], to.socket);
            }
        }
    }
}
