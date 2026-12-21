//! Checks of the sockets of the transport, on the loopback interface.
//!
//! A burst is sent while nobody reads the socket, which is a reader as slow
//! as one can be: what it receives has to wait in the socket, and nothing
//! depends on how fast either side runs.

use std::net::{Ipv4Addr, SocketAddr};

use super::*;

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// What a datagram of QUIC carries at most here.
const DATAGRAM: usize = 1452;

/// A receive buffer that holds as many datagrams of QUIC on Linux as the
/// default buffer of Windows, 64 KiB, holds where a datagram is charged
/// what it carries: 46. Linux doubles what is asked and charges 2315 bytes
/// for each.
const AS_SMALL_AS_ON_WINDOWS: usize = 52 * 1024;

/// Sends `bytes` to `to` in datagrams of QUIC's size, as fast as they go,
/// and returns how many were sent.
fn burst(to: SocketAddr, bytes: usize) -> usize {
    let sender = UdpSocket::bind(LOCALHOST).unwrap();
    let datagram = [0x5a; DATAGRAM];
    let count = bytes.div_ceil(DATAGRAM);
    for _ in 0..count {
        sender.send_to(&datagram, to).unwrap();
    }
    count
}

/// Reads what waits in `socket`, without waiting for more, and returns how
/// many datagrams there were.
fn take_all(socket: &UdpSocket) -> usize {
    socket.set_nonblocking(true).unwrap();
    let mut room = [0; 2 * DATAGRAM];
    let mut taken = 0;
    while socket.recv(&mut room).is_ok() {
        taken += 1;
    }
    taken
}

#[test]
fn a_socket_says_what_buffers_it_has() {
    let socket = Socket::bind(LOCALHOST, Sizes::WANTED).unwrap();

    let handle = SockRef::from(&socket.udp);
    let Buffers { receive, send } = socket.buffers;
    assert_eq!(receive.asked, RECEIVE_BUFFER);
    assert_eq!(send.asked, SEND_BUFFER);
    assert_eq!(
        receive.granted,
        system::granted(handle.recv_buffer_size().unwrap())
    );
    assert_eq!(
        send.granted,
        system::granted(handle.send_buffer_size().unwrap())
    );
}

#[test]
fn a_socket_gets_larger_buffers_than_the_system_gives_by_itself() {
    let socket = Socket::bind(LOCALHOST, Sizes::WANTED).unwrap();

    // A system with a lower limit grants less than was asked, but more
    // than it gives a socket that asks for nothing.
    for room in [socket.buffers.receive, socket.buffers.send] {
        assert!(
            room.granted > room.default || !room.is_short(),
            "the socket has {room:?}"
        );
    }
}

#[test]
fn a_buffer_that_got_less_than_was_asked_is_short() {
    let room = |granted| Room {
        default: 1,
        asked: 10,
        granted,
    };

    assert!(room(9).is_short());
    assert!(!room(10).is_short());
    assert!(!room(11).is_short());
}

#[test]
fn a_keyframe_that_arrives_at_once_waits_whole_for_a_reader_that_is_late() {
    let socket = Socket::bind(LOCALHOST, Sizes::WANTED).unwrap();
    let receive = socket.buffers.receive;
    if receive.is_short() {
        // The limit of this system is below what a keyframe needs, which is
        // reported at start-up: there is nothing more to see here.
        return;
    }

    let sent = burst(socket.udp.local_addr().unwrap(), LARGEST_KEYFRAME);

    assert_eq!(take_all(&socket.udp), sent, "the socket has {receive:?}");
    assert!(matches!(socket.drops.count(), None | Some(0)));
}

#[test]
fn what_a_socket_drops_for_want_of_room_is_counted_where_the_system_counts_it() {
    let small = Sizes {
        receive: AS_SMALL_AS_ON_WINDOWS,
        send: SEND_BUFFER,
    };
    let socket = Socket::bind(LOCALHOST, small).unwrap();
    let before = socket.drops.count();

    let sent = burst(socket.udp.local_addr().unwrap(), LARGEST_KEYFRAME);
    let received = take_all(&socket.udp);

    let (Some(before), Some(after)) = (before, socket.drops.count()) else {
        // This system keeps no count for a socket, before or after.
        assert_eq!(socket.drops.count(), None);
        return;
    };
    assert!(received < sent, "{received} of {sent} datagrams arrived");
    let dropped = u64::try_from(sent - received).unwrap();
    assert_eq!(after - before, dropped);
}
