//! Which threads of a host say that its stream waits for them.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::thread;

use cast_core::urgent;
use cast_identity::Identity;
use cast_render::backend::null::NullRenderer;
use cast_session::{ClientPipeline, HostPipeline, StopSignal};
use cast_transport::Listener;
use cast_transport::backend::quic::{self, QuicListener};

use crate::common::{PATIENCE, start_client, synthetic_host};

#[test]
fn the_thread_that_streams_and_that_of_the_connection_are_urgent() {
    let said = Arc::new(Mutex::new(Vec::new()));
    urgent::put_first_by({
        let said = Arc::clone(&said);
        move || {
            let name = thread::current().name().unwrap().to_owned();
            said.lock().unwrap().push(name);
        }
    });
    let identity = Identity::generate().unwrap();
    let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let limits = HostPipeline::RECEIVE_LIMITS;
    let mut listener = QuicListener::bind(any_port, &identity, limits).unwrap();
    let client = quic::connect(
        [listener.local_address()],
        identity.fingerprint(),
        &Identity::generate().unwrap(),
        ClientPipeline::RECEIVE_LIMITS,
    );
    let client = start_client(client.unwrap(), NullRenderer);
    let connection = listener.accept(PATIENCE).unwrap().connection;
    let host = synthetic_host(connection, Some(3));

    thread::Builder::new()
        .name("streams".to_owned())
        .spawn(move || host.run(&StopSignal::new()).unwrap())
        .unwrap()
        .join()
        .unwrap();
    client.finished().unwrap();

    let mut said = said.lock().unwrap().clone();
    said.sort();
    // Of the connection there is one thread on each side.
    assert_eq!(said, ["cast-quic", "cast-quic", "streams"]);
}
