//! What other systems do with the buffers of a socket: they report what
//! they granted, and keep no count of drops for one socket.
//!
//! Windows counts the datagrams it could not deliver for the whole machine
//! only, as the "Receive Errors" of `netstat -s -p udp`.

use std::net::UdpSocket;

/// How a user lets a socket have the buffers it asks for.
pub(super) const RAISE_THE_LIMIT: &str = "the system sets the limit";

/// What a buffer holds by a request, from what the system says it holds.
pub(super) fn granted(reported: usize) -> usize {
    reported
}

/// No count of what one socket dropped.
#[derive(Debug)]
pub(super) struct Drops;

impl Drops {
    pub(super) fn of(_socket: &UdpSocket) -> Self {
        Self
    }

    #[expect(
        clippy::unused_self,
        reason = "the same method as on a system that counts"
    )]
    pub(super) fn count(&self) -> Option<u64> {
        None
    }
}
