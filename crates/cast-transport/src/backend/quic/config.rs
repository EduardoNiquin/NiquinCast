//! Limits and timings of the QUIC transport.
//!
//! They live together because they depend on each other: what a peer can
//! make this side hold in memory is the product of several of them.

use std::sync::Arc;
use std::time::Duration;

use quinn::{IdleTimeout, TransportConfig, VarInt};

/// Largest message this transport sends. What it accepts is for each
/// connection to say.
pub(super) const MAX_MESSAGE_LEN: usize = 64 * 1024 * 1024;

/// Messages that may wait for the receiver before the peer is slowed down.
pub(super) const RECEIVE_QUEUE_CAPACITY: usize = 8;

/// Clients that may wait to be accepted at once, counting those that are
/// still connecting.
pub(super) const WAITING_CLIENTS: usize = 4;

/// How long a peer may go without taking or acknowledging data that waits
/// for it. A peer that is silent is gone sooner, through the idle timeout:
/// this is for one that keeps its connection alive and nothing else.
pub(super) const STALL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long an endpoint waits for its last packets to leave when it is dropped.
pub(super) const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

/// Silence after which a peer is considered gone.
const IDLE_TIMEOUT_MILLIS: u32 = 5_000;

/// Keeps a connection alive while no messages flow, well inside the timeout.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(1);

/// Streams the peer may have open at once: the unreliable messages that can
/// be in transit together. At 60 messages per second that is one second of
/// round trip; a sender that needs more is told the connection is congested.
const MAX_CONCURRENT_STREAMS: u32 = 64;

/// How both ends of a connection run QUIC.
pub(super) fn transport() -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    transport
        .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(IDLE_TIMEOUT_MILLIS))))
        .keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
        .max_concurrent_uni_streams(VarInt::from_u32(MAX_CONCURRENT_STREAMS))
        // Every stream of this transport is unidirectional.
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        // Messages leave in the order they were sent, each one whole before
        // the next. Taking turns would let a small message overtake a large
        // one sent before it, and delay both.
        .send_fairness(false);
    Arc::new(transport)
}
