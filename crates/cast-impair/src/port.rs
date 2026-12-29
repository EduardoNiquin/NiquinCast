//! Ports for the far end of a link that is not there yet.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::process;
use std::sync::atomic::{AtomicU16, Ordering};

/// Ports that neither Linux nor Windows gives to a socket that asks for any.
const FIRST: u16 = 20_000;
const COUNT: u16 = 10_000;

/// A UDP port of this machine that is free, for somebody who opens it later
/// and may do so more than once. Returns `None` if none is.
///
/// One that a socket had which asked for any port is not good for that: once
/// that socket is closed the system gives it to another that asks, as those
/// of the tests that run at the same time do. A link then leads to a stranger.
/// This one is given out once in a program, and never by the system.
#[must_use]
pub fn port_of_its_own() -> Option<SocketAddr> {
    static GIVEN: AtomicU16 = AtomicU16::new(0);
    // Two programs that run at the same time begin at different ones.
    let begin = process::id() % u32::from(COUNT);
    (0..COUNT).find_map(|_| {
        let given = u32::from(GIVEN.fetch_add(1, Ordering::Relaxed));
        let offset = u16::try_from((begin + given) % u32::from(COUNT)).ok()?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, FIRST + offset));
        UdpSocket::bind(address).is_ok().then_some(address)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_is_free_and_given_once() {
        let given = [(); 50].map(|()| port_of_its_own().unwrap());

        for (count, address) in given.iter().enumerate() {
            assert!(!given[..count].contains(address));
            assert!((FIRST..FIRST + COUNT).contains(&address.port()));
        }
        assert!(UdpSocket::bind(given[0]).is_ok());
    }
}
