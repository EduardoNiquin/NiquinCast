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
    /// The sockets of that side that sent something, and to where, in the
    /// order they began to.
    sessions: Vec<(SocketAddrV4, SocketAddrV4)>,
}

impl Known {
    /// Whether what `from` sends to `to` arrives. The network that learns
    /// sends the first session to an address and port the long way, for as
    /// long as it lasts, and nothing of it arrives, nor what answers it. It
    /// lets in what answers the others, and nothing else.
    fn lets_through(&mut self, from: &Seen, to: &Seen) -> bool {
        if self.learning == Some(from.side) {
            let session = (from.socket, to.at);
            if !self.sessions.contains(&session) {
                self.sessions.push(session);
            }
            self.is_learned(session)
        } else if self.learning == Some(to.side) {
            self.is_learned((to.socket, from.at))
        } else {
            true
        }
    }

    fn is_learned(&self, session: (SocketAddrV4, SocketAddrV4)) -> bool {
        let mut alike = self.sessions.iter().filter(|(_, to)| *to == session.1);
        alike.next().is_some_and(|first| *first != session) && alike.any(|one| *one == session)
    }
}

#[derive(Clone, Default)]
pub(super) struct Internet(Arc<Mutex<Known>>);

impl Internet {
    /// An internet with a network in front of `side` that learns.
    pub(super) fn learning_in_front_of(side: Side) -> Self {
        let internet = Self::default();
        internet.0.lock().unwrap().learning = Some(side);
        internet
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
