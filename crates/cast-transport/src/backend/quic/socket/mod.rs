//! The UDP socket of an endpoint, with buffers sized for a keyframe that
//! arrives at once.
//!
//! What arrives while the socket is full is dropped by the system before
//! QUIC sees it. QUIC takes it for a loss on the path, sends it again a
//! round trip later, and the frame it belonged to waits for it. A keyframe
//! leaves the host in one burst and arrives as one, so the socket of a
//! client has to hold one whole, whenever its reader is late (ADR 0028).
//!
//! A system may grant less than is asked, without an error: Linux grants up
//! to `net.core.rmem_max` and `net.core.wmem_max`. Each socket says once
//! what it asked for and what it got.

#[cfg(not(target_os = "linux"))]
mod elsewhere;
#[cfg(target_os = "linux")]
mod linux;

use std::io;
use std::net::{SocketAddr, UdpSocket};

use socket2::SockRef;

#[cfg(not(target_os = "linux"))]
use self::elsewhere as system;
#[cfg(target_os = "linux")]
use self::linux as system;

/// The largest keyframe a socket has to hold, in bytes: the largest the
/// card made in the measurements of ADR 0028, a 4K picture that is all new
/// at 200 Mbit/s (761 kB), rounded up.
const LARGEST_KEYFRAME: usize = 768 * 1024;

/// The most packets QUIC sends at once: the largest burst of its pacer
/// (`MAX_BURST_SIZE` in `quinn-proto`), of the largest packets it sends
/// here, which carry 1452 bytes.
const LARGEST_SEND_BURST: usize = 256 * 1452;

/// What a system charges a socket for a datagram, as a multiple of what it
/// carries: Linux charges 2315 bytes for one of 1452, measured. A buffer
/// asked for in these terms holds what it is meant for there.
const CHARGE: usize = 2;

/// What a socket asks to hold of what it receives: a keyframe.
pub(super) const RECEIVE_BUFFER: usize = LARGEST_KEYFRAME * CHARGE;

/// What a socket asks to hold of what it sends: one burst of the pacer, so
/// that a burst does not wait for the system to make room.
pub(super) const SEND_BUFFER: usize = LARGEST_SEND_BURST * CHARGE;

/// The sizes a socket asks for its buffers, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sizes {
    pub(super) receive: usize,
    pub(super) send: usize,
}

impl Sizes {
    /// What every socket of this transport asks for.
    pub(super) const WANTED: Self = Self {
        receive: RECEIVE_BUFFER,
        send: SEND_BUFFER,
    };
}

/// One buffer of a socket: what the system gave it by itself, what was
/// asked for and what the system granted, all in the terms of the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Room {
    pub(super) default: usize,
    pub(super) asked: usize,
    pub(super) granted: usize,
}

impl Room {
    /// Whether the system granted less than was asked.
    pub(super) fn is_short(&self) -> bool {
        self.granted < self.asked
    }
}

/// Both buffers of a socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Buffers {
    pub(super) receive: Room,
    pub(super) send: Room,
}

/// A UDP socket bound for QUIC, and what it can tell about itself.
#[derive(Debug)]
pub(super) struct Socket {
    pub(super) udp: UdpSocket,
    pub(super) buffers: Buffers,
    pub(super) drops: Drops,
}

impl Socket {
    /// Binds a socket to `address` and asks for buffers of `sizes`. What the
    /// system granted is logged, once, and kept in [`Socket::buffers`].
    ///
    /// A buffer the system refuses to resize keeps the size it had: a
    /// socket that drops more is still a socket.
    pub(super) fn bind(address: SocketAddr, sizes: Sizes) -> io::Result<Self> {
        let udp = UdpSocket::bind(address)?;
        let handle = SockRef::from(&udp);
        let receive = resize(
            sizes.receive,
            || handle.recv_buffer_size(),
            |bytes| handle.set_recv_buffer_size(bytes),
        )?;
        let send = resize(
            sizes.send,
            || handle.send_buffer_size(),
            |bytes| handle.set_send_buffer_size(bytes),
        )?;
        let buffers = Buffers { receive, send };
        report(&buffers);

        let drops = Drops(system::Drops::of(&udp));
        Ok(Self {
            udp,
            buffers,
            drops,
        })
    }
}

/// The count of what a socket dropped for want of room.
#[derive(Debug)]
pub(super) struct Drops(system::Drops);

impl Drops {
    /// What the socket has dropped so far, as the system counts it, or
    /// `None` where the system keeps no such count for a socket.
    ///
    /// Linux counts what it queues at once: one datagram, or several that
    /// arrived together and were kept as one, as on the loopback interface.
    pub(super) fn count(&self) -> Option<u64> {
        self.0.count()
    }
}

/// Asks for a buffer of `asked` bytes, through `set`, and reads with `get`
/// what the system made of it.
fn resize(
    asked: usize,
    get: impl Fn() -> io::Result<usize>,
    set: impl FnOnce(usize) -> io::Result<()>,
) -> io::Result<Room> {
    let default = system::granted(get()?);
    if let Err(error) = set(asked) {
        tracing::debug!(%error, asked, "the system refused to resize a buffer of the socket");
    }
    Ok(Room {
        default,
        asked,
        granted: system::granted(get()?),
    })
}

/// Says what the buffers of a socket were asked for and what they got: as
/// a warning when the system granted less.
fn report(buffers: &Buffers) {
    let Buffers { receive, send } = buffers;
    if receive.is_short() || send.is_short() {
        tracing::warn!(
            receive_asked = receive.asked,
            receive_granted = receive.granted,
            send_asked = send.asked,
            send_granted = send.granted,
            raise = system::RAISE_THE_LIMIT,
            "the system granted the socket smaller buffers than asked for: a keyframe may lose \
             packets on the way in"
        );
    } else {
        tracing::info!(
            receive = receive.granted,
            receive_default = receive.default,
            send = send.granted,
            send_default = send.default,
            "the socket has the buffers it asked for"
        );
    }
}

#[cfg(test)]
mod tests;
