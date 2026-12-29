//! The sockets of a connection, sized for a keyframe that arrives at once.

use super::super::link::Endpoint;
use super::super::socket::{Buffers, RECEIVE_BUFFER, Room, SEND_BUFFER};
use super::*;

/// Whether `room` is what a socket of the transport asks for, or as much
/// of it as the system grants.
fn sized(room: Room, wanted: usize) -> bool {
    room.asked == wanted && (!room.is_short() || room.granted > room.default)
}

fn assert_sized(buffers: Buffers) {
    assert!(sized(buffers.receive, RECEIVE_BUFFER), "{buffers:?}");
    assert!(sized(buffers.send, SEND_BUFFER), "{buffers:?}");
}

#[test]
fn a_host_listens_on_a_socket_sized_for_a_keyframe() {
    let identity = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();

    assert_sized(listener.endpoint.socket.as_ref().unwrap().buffers);
}

#[test]
fn a_client_connects_from_a_socket_sized_for_a_keyframe() {
    // What `connect` opens, before it connects anywhere.
    let endpoint = Endpoint::open(LOCALHOST, None).unwrap();

    assert_sized(endpoint.socket.as_ref().unwrap().buffers);
}
