//! A relay by UDP, which is how a stream wants to travel: what is lost holds
//! up nothing.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use socket2::SockRef;
use tokio::net::UdpSocket;
use tokio::time::{Instant, MissedTickBehavior, interval};

use super::frames::MOST_DATAGRAM;
use super::knock::{self, COOKIE_LEN, Cookie, Knock, Reply, Wish};
use super::pass::Pass;
use super::{Ended, Ends, is_given_up};

/// Between two looks whether there is reason to knock, and so between two
/// knocks. The first ones show an address, and wait for the other machine.
const KNOCK_INTERVAL: Duration = Duration::from_millis(100);

/// How long the server may be silent before it is asked whether it still knows
/// this machine. Two that are connected say something twenty times a second.
const QUIET: Duration = Duration::from_millis(500);

/// How long a server is knocked at that has not said anything yet, before UDP
/// is taken to be of no use: two trips there and back of 300 ms, and one
/// that is lost.
const FIRST_ANSWER: Duration = Duration::from_millis(1_500);

/// Silence after which another socket is opened: the address of this machine
/// may have changed, and a socket keeps the one it began with.
const ANOTHER_SOCKET: Duration = Duration::from_secs(2);

/// Bytes the socket is asked to hold of what arrives while its reader is
/// held up: a keyframe comes at once. The system may grant less.
const RECEIVE_BUFFER: usize = 1024 * 1024;

/// One side of the relay as it stands.
struct Knocker<'a> {
    pass: &'a Pass,
    /// How often it has knocked.
    knocks: u64,
    cookie: Cookie,
    /// Whether both machines are there, as far as is known.
    is_ready: bool,
}

/// Carries what comes and goes between `ends` and the server at `server`,
/// until it is over. Returns that the server is silent if it does not answer
/// at all, or not any more.
pub(super) async fn carry(server: SocketAddr, pass: &Pass, ends: &mut Ends) -> Ended {
    let began_at = Instant::now();
    let mut heard_at = None;
    let mut knocker = Knocker {
        pass,
        knocks: 0,
        cookie: [0; COOKIE_LEN],
        is_ready: false,
    };
    loop {
        // One that cannot be opened now may be a moment later.
        if let Ok(socket) = connected_to(server).await
            && let Some(ended) = over(&socket, &mut knocker, ends, &mut heard_at).await
        {
            return ended;
        }
        let is_over = match heard_at {
            Some(heard_at) => is_given_up(heard_at),
            None => began_at.elapsed() >= FIRST_ANSWER,
        };
        if is_over {
            return Ended::Silent;
        }
        tokio::time::sleep(KNOCK_INTERVAL).await;
    }
}

/// Carries by `socket` until it is over, or it is time for another socket.
async fn over(
    socket: &UdpSocket,
    knocker: &mut Knocker<'_>,
    ends: &mut Ends,
    heard_at: &mut Option<Instant>,
) -> Option<Ended> {
    let opened_at = Instant::now();
    let mut knocks = interval(KNOCK_INTERVAL);
    knocks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut buffer = [0; MOST_DATAGRAM + 1];
    loop {
        tokio::select! {
            leaves = ends.outgoing.recv(), if knocker.is_ready || ends.outgoing.is_closed() => {
                let Some(datagram) = leaves else {
                    let _ = socket.send(&knocker.says(Wish::Leave)).await;
                    return Some(Ended::Done);
                };
                // One that cannot be sent is one that is lost.
                let _ = socket.send(&datagram).await;
            }
            came = socket.recv(&mut buffer) => {
                // An error is about something sent before, to a server that
                // was not there.
                let Ok(len @ 1..=MOST_DATAGRAM) = came else { continue };
                let datagram = &buffer[..len];
                if knock::is_one(datagram) {
                    let Some(reply) = Reply::read(datagram, &knocker.pass.key) else { continue };
                    *heard_at = Some(Instant::now());
                    match reply {
                        Reply::Show(cookie) => {
                            knocker.cookie = cookie;
                            let _ = socket.send(&knocker.says(Wish::Enter)).await;
                        }
                        Reply::Wait => {}
                        Reply::Ready => {
                            knocker.is_ready = true;
                            ends.are_ready();
                        }
                        Reply::Closed => return Some(Ended::Closed),
                    }
                } else {
                    *heard_at = Some(Instant::now());
                    ends.came(Bytes::copy_from_slice(datagram));
                }
            }
            _ = knocks.tick() => {
                let silent = heard_at.unwrap_or(opened_at).elapsed();
                if silent >= ANOTHER_SOCKET && opened_at.elapsed() >= ANOTHER_SOCKET
                    || heard_at.is_none() && silent >= FIRST_ANSWER
                {
                    return None;
                }
                if !knocker.is_ready || silent >= QUIET {
                    let _ = socket.send(&knocker.says(Wish::Enter)).await;
                }
            }
        }
    }
}

impl Knocker<'_> {
    fn says(&mut self, wish: Wish) -> Vec<u8> {
        self.knocks += 1;
        let Pass { key, sealed, .. } = self.pass;
        Knock::write(wish, self.knocks, sealed, &self.cookie, key)
    }
}

/// A socket that hears nobody but `server`.
async fn connected_to(server: SocketAddr) -> io::Result<UdpSocket> {
    let any: SocketAddr = match server {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let socket = UdpSocket::bind(any).await?;
    let _ = SockRef::from(&socket).set_recv_buffer_size(RECEIVE_BUFFER);
    socket.connect(server).await?;
    Ok(socket)
}
