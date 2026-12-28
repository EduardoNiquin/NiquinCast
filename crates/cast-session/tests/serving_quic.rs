//! Who a host serves, over a real network connection on the loopback
//! interface: what a client is told has to arrive before its connection
//! ends, and a client that crashed is only known to be gone by its silence.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_frame::Codec;
use cast_impair::{Conditions, Relay};
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_render::backend::null::NullRenderer;
use cast_session::{ClientPipeline, HostPipeline, SessionError};
use cast_transport::backend::quic::{self, Identity, QuicListener};
use cast_transport::{Connection, Delivery, Fingerprint, Received};

use crate::common::serving::{Factory, ServingHost};
use crate::common::{PATIENCE, next_message, start_client};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// How long a host takes to find out by its silence that a client is gone.
const SILENCE: Duration = Duration::from_secs(5);

/// A host that serves clients on a port the system chose.
struct Host {
    serving: ServingHost,
    address: SocketAddr,
    fingerprint: Fingerprint,
}

impl Host {
    fn with(factory: &Arc<Factory>) -> Self {
        let identity = Identity::generate().unwrap();
        let limits = HostPipeline::RECEIVE_LIMITS;
        let listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
        Self {
            address: listener.local_address(),
            fingerprint: identity.fingerprint(),
            serving: ServingHost::on(listener, factory),
        }
    }

    /// Connects to this host by way of `address`, as `client`.
    fn connect_through(&self, address: SocketAddr, client: &Identity) -> Connection {
        let limits = ClientPipeline::RECEIVE_LIMITS;
        quic::connect([address], self.fingerprint, client, limits).unwrap()
    }
}

fn greet(connection: &mut Connection, version: u16) {
    let greeting = Message::Hello {
        version,
        codecs: vec![Codec::Raw],
    };
    let sender = &mut connection.sender;
    sender.send(Delivery::Reliable, greeting.encode()).unwrap();
}

/// Greets, and waits until the stream has begun.
fn streamed_to(connection: &mut Connection) {
    greet(connection, PROTOCOL_VERSION);
    let greeting = next_message(connection);
    assert!(matches!(greeting, Some(Message::Hello { .. })));
    let frame = next_message(connection);
    assert!(matches!(frame, Some(Message::Video(_))), "got {frame:?}");
}

#[test]
fn a_client_that_is_refused_learns_why_across_the_network() {
    let factory = Factory::of_a_test_pattern();
    let host = Host::with(&factory);
    let mut first = host.connect_through(host.address, &Identity::generate().unwrap());
    streamed_to(&mut first);

    let second = host.connect_through(host.address, &Identity::generate().unwrap());
    let ended = start_client(second, NullRenderer).finished();

    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Busy))),
        "the second client ended with {ended:?}"
    );
    drop(first);
    host.serving.stopped();
}

#[test]
fn a_client_of_another_version_reads_the_greeting_of_its_host_however_late_it_looks() {
    let factory = Factory::of_a_test_pattern();
    let host = Host::with(&factory);
    let mut old = host.connect_through(host.address, &Identity::generate().unwrap());

    greet(&mut old, PROTOCOL_VERSION - 1);
    std::thread::sleep(Duration::from_millis(300));

    let Received::Message(greeting, _) = old.receiver.recv(PATIENCE).unwrap() else {
        panic!("the greeting did not come");
    };
    // By the bytes, as a program reads them that was built long before.
    assert_eq!(greeting[..5], *b"\x01NQCT");
    assert_eq!(greeting[5..7], PROTOCOL_VERSION.to_le_bytes());
    // The connection is there until this side lets go of it.
    let after = old.receiver.recv(Duration::from_millis(100)).unwrap();
    assert_eq!(after, Received::TimedOut);
    drop(old);
    host.serving.stopped();
}

#[test]
fn a_client_that_vanished_and_comes_again_does_not_wait_for_its_silence_to_be_noticed() {
    /// A link that is no obstacle.
    const WIDE: Conditions = Conditions {
        bytes_per_second: NonZeroU32::new(100_000_000).unwrap(),
        delay: Duration::ZERO,
        queue_bytes: 1024 * 1024,
        loss: None,
    };
    let factory = Factory::of_a_test_pattern();
    let host = Host::with(&factory);
    let client = Identity::generate().unwrap();
    let relay = Relay::start(LOCALHOST, host.address, WIDE).unwrap();
    let mut older = host.connect_through(relay.address(), &client);
    streamed_to(&mut older);

    // From here on the host hears nothing of that connection, not even that
    // it is over.
    drop(relay);
    let came = Instant::now();
    let mut newer = host.connect_through(host.address, &client);
    streamed_to(&mut newer);
    let took = came.elapsed();

    assert!(took < SILENCE / 2, "it waited {took:?}");
    assert_eq!(factory.most_alive(), 1);
    drop((older, newer));
    host.serving.stopped();
}
