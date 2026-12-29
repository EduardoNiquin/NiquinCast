//! How much of the disk strangers can fill through the log file of a host.
//!
//! In a file of its own: the log is one for the whole process.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use cast_core::logging::{self, LogConfig};
use cast_identity::Identity;
use cast_proto::{Message, Refusal};
use cast_session::{ClientPipeline, HostPipeline};
use cast_transport::backend::quic::{self, QuicListener};

use crate::common::next_message;
use crate::common::serving::{Door, Factory, ServingHost};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Packets that are of no connection: more than a second of them.
const PACKETS: usize = 20_000;

/// What a stranger may have a host write for each time it connects, for whoever
/// wants to know why somebody did not get in.
const EACH_TIME: u64 = 4_000;

const TIMES: u64 = 10;

#[test]
fn packets_that_make_no_sense_leave_nothing_in_the_file_and_strangers_little() {
    let directory = tempfile::tempdir().unwrap();
    // As the program keeps its log, but for the place.
    let config = LogConfig {
        directory: directory.path().to_owned(),
        ..LogConfig::for_app("host").unwrap()
    };
    let log = logging::init(&config).unwrap();
    let size = || -> u64 {
        let files = std::fs::read_dir(directory.path()).unwrap();
        files
            .map(|file| file.unwrap().metadata().unwrap().len())
            .sum()
    };
    let identity = Identity::generate().unwrap();
    let door = Door::of(identity.fingerprint(), Vec::new());
    let limits = HostPipeline::RECEIVE_LIMITS;
    let listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
    let address = listener.local_address();
    let host = ServingHost::behind(&door, listener, &Factory::of_a_test_pattern());

    let socket = UdpSocket::bind(LOCALHOST).unwrap();
    for number in 0..PACKETS {
        // Of a connection that never was, and the first of one that is none.
        let first = if number % 2 == 0 { 0x40 } else { 0xC0 };
        let mut packet = [0; 60];
        packet[0] = first;
        packet[1..9].copy_from_slice(&number.to_le_bytes());
        socket.send_to(&packet, address).unwrap();
        if number % 100 == 0 {
            // For the host to take them all.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    for _ in 0..TIMES {
        let stranger = Identity::generate().unwrap();
        let limits = ClientPipeline::RECEIVE_LIMITS;
        let mut connection =
            quic::connect([address], identity.fingerprint(), &stranger, limits).unwrap();
        next_message(&mut connection);
        let why = next_message(&mut connection);
        assert_eq!(why, Some(Message::Refused(Refusal::Unpaired)));
    }
    host.stopped();
    // Writes what is still to be written.
    drop(log);

    let size = size();
    assert!(size > 0, "nothing was logged at all");
    assert!(size < TIMES * EACH_TIME, "the file has {size} bytes");
}
