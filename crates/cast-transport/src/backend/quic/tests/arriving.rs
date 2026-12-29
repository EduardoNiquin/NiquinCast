//! How long a client may take to connect, and what one that never does
//! takes from the others.

use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_identity::{Fingerprint, Identity};
use quinn::{IdleTimeout, TransportConfig, VarInt};

use super::slow_link::{Conditions, Loss, QUEUE_BYTES, SlowLink};
use super::{LOCALHOST, ROOMY, accept, connect, eventually};
use crate::backend::quic::config::{HANDSHAKE_TIMEOUT, WAITING_FROM_ONE_ADDRESS};
use crate::backend::quic::link::Endpoint;
use crate::backend::quic::{QuicListener, SERVER_NAME, tls};

/// A link that loses nothing, `delay` long each way.
fn far(delay: Duration) -> Conditions {
    Conditions {
        bytes_per_second: NonZeroU32::new(10_000_000).unwrap(),
        delay,
        queue_bytes: QUEUE_BYTES,
        loss: None,
    }
}

/// Begins to connect to the host at `address` and is patient: it goes on
/// trying for a minute, whatever it does not hear.
fn try_for_long(address: SocketAddr, host: Fingerprint) {
    let own = Identity::generate().unwrap();
    let (mut config, _) = tls::client(Some(host), &own, ROOMY, false).unwrap();
    let mut transport = TransportConfig::default();
    let minute = IdleTimeout::from(VarInt::from_u32(60_000));
    transport.max_idle_timeout(Some(minute));
    config.transport_config(Arc::new(transport));
    let endpoint = Endpoint::open(LOCALHOST, None).unwrap();
    let _ = endpoint.runtime.block_on(async {
        let connecting = endpoint.quic.connect_with(config, address, SERVER_NAME);
        connecting.unwrap().await
    });
}

#[test]
fn a_client_that_goes_on_trying_and_never_connects_does_not_keep_its_place() {
    let identity = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let (address, fingerprint) = (listener.local_address(), identity.fingerprint());
    // They hear that they have to prove their address, and nothing more:
    // they go on asking, so that the host never finds them silent.
    let links: Vec<_> = (0..WAITING_FROM_ONE_ADDRESS)
        .map(|_| {
            let link = SlowLink::with(address, far(Duration::from_millis(100)));
            let through = link.address();
            thread::spawn(move || try_for_long(through, fingerprint));
            assert!(eventually(|| !link.datagrams_from_host().is_empty()));
            link.stop_carrying_to_clients();
            link
        })
        .collect();
    assert!(
        eventually(|| connect(address, fingerprint, ROOMY).is_err()),
        "the places were never taken"
    );
    let taken = Instant::now();

    let mut let_in = false;
    while !let_in && taken.elapsed() < 2 * HANDSHAKE_TIMEOUT {
        let_in = connect(address, fingerprint, ROOMY).is_ok();
        thread::sleep(Duration::from_millis(20));
    }

    let waited = taken.elapsed();
    assert!(let_in, "nobody was let in for {waited:?}");
    // The last of them asks again seven seconds after it began, and a host
    // that goes by silence alone waits for it five seconds more.
    let most = HANDSHAKE_TIMEOUT + Duration::from_secs(2);
    assert!(waited < most, "the places were kept for {waited:?}");
    drop(links);
}

#[test]
fn a_client_that_is_far_away_connects_although_packets_are_lost() {
    // One in three of what the host sends, wherever that falls.
    let conditions = Conditions {
        loss: Some(Loss {
            one_in: NonZeroU64::new(3).unwrap(),
            in_bursts_of: NonZeroU64::MIN,
            scattered: true,
        }),
        ..far(Duration::from_millis(150))
    };
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::with(listener.local_address(), conditions);

    for time in 0..6 {
        let client = connect(link.address(), identity.fingerprint(), ROOMY);

        assert!(client.is_ok(), "time {time} it got {client:?}");
        accept(&mut listener);
    }
}
