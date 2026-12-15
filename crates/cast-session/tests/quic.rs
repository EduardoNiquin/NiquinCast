//! End-to-end check: host and client pipelines connected over QUIC on the
//! loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::thread;

use cast_codec::backend::raw::RawDecoder;
use cast_session::ClientPipeline;
use cast_transport::backend::quic::{self, Identity, QuicListener};

use crate::common::{RecordingRenderer, assert_presented, frame_indices, synthetic_host};

const FRAME_COUNT: u64 = 30;

#[test]
fn every_frame_crosses_a_real_network_connection_intact() {
    let identity = Identity::generate().unwrap();
    let any_port = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let mut listener = QuicListener::bind(any_port, &identity).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = thread::spawn(move || {
        let connection = quic::connect(address, fingerprint).unwrap();
        ClientPipeline::new(connection, Box::new(RawDecoder), Box::new(renderer)).run()
    });
    let host_summary = synthetic_host(listener.accept().unwrap(), Some(FRAME_COUNT))
        .run()
        .unwrap();
    let client_summary = client.join().unwrap().unwrap();

    // A machine busy enough to stall the test may make the host skip a
    // frame, so what is checked is that every frame it did send arrived.
    assert_eq!(
        host_summary.frames_sent + host_summary.frames_skipped,
        FRAME_COUNT
    );
    assert_eq!(
        (client_summary.frames_presented, client_summary.frames_lost),
        (host_summary.frames_sent, 0)
    );
    let presented = presented.lock().unwrap();
    let indices = frame_indices(&presented);
    assert!(
        indices.is_sorted_by(|a, b| a < b),
        "out of order: {indices:?}"
    );
    assert_presented(&presented, &indices);
}
