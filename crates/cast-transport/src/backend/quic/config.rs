//! Limits and timings of the QUIC transport.
//!
//! They live together because they depend on each other: what a peer can
//! make this side hold in memory is the product of several of them.

use std::sync::Arc;
use std::time::Duration;

use quinn::{IdleTimeout, TransportConfig, VarInt};

use super::congestion::RealTimeControllers;
use super::socket::RECEIVE_BUFFER;
use super::standstill::ThroughStandstills;

use crate::ReceiveLimits;

/// Largest message this transport sends. What it accepts is for each
/// connection to say.
pub(super) const MAX_MESSAGE_LEN: usize = 64 * 1024 * 1024;

/// Messages that may wait for the receiver before the peer is slowed down,
/// or, unreliable ones, lost.
pub(super) const RECEIVE_QUEUE_CAPACITY: usize = 8;

/// Unreliable messages that may wait to leave, besides the one leaving,
/// before a sender is made to wait. A sender that heeds congestion never
/// has more than one waiting.
pub(super) const SEND_QUEUE_CAPACITY: usize = 8;

/// Prompt messages that may wait to leave. Beyond them one that is sent is
/// lost: the connection carries nothing just then, and what waits is late
/// already.
pub(super) const PROMPT_QUEUE_CAPACITY: usize = 8;

/// The time a peer may wait before it acknowledges what it received:
/// QUIC's default.
pub(super) const MAX_ACK_DELAY: Duration = Duration::from_millis(25);

/// Clients that may wait to be accepted at once, counting those that are
/// still connecting. Each may have the host hold about a reliable message
/// and what a handshake takes: some megabytes for all of them.
pub(super) const WAITING_CLIENTS: usize = 64;

/// How many of those may be from one address, so that nobody holds all the
/// places from one machine.
pub(super) const WAITING_FROM_ONE_ADDRESS: usize = 4;

/// Clients that a host meets at once through a pipe that somebody else
/// carries. Each costs it two threads, some sockets and up to 40 small packets
/// a second for as long as it takes, which is seconds.
pub(super) const INTRODUCED_CLIENTS: usize = 4;

/// How long a client may take to connect, from when it has proved its
/// address. One 300 ms away whose host has to answer three times, because
/// the first two answers were lost, takes six seconds; a third loss in a
/// row would take six more. Silence alone is not enough of a limit: a client
/// that says a little now and then is never silent.
pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);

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

/// Streams the peer may have open at once: the one that carries its
/// reliable messages. Unreliable messages travel in datagrams.
pub(super) const MAX_CONCURRENT_STREAMS: u32 = 1;

/// Bytes of the number a reliable message has where a connection may go on
/// by another path.
pub(super) const NUMBER_LEN: usize = 8;

/// Bytes that come with a reliable message on its stream: the kind of the
/// stream, and the length and the number of the message.
const FRAMING: u64 = 1 + 4 + 8;

/// Bytes of datagrams that QUIC holds for sending, beyond which the rest of
/// a message waits whole in its queue. They leave in the order they came, so
/// a prompt message waits behind them: 50 ms at 2.5 Mbit/s. With half as
/// much, a connection without a limit carries less.
const DATAGRAM_SEND_BUFFER: usize = 16 * 1024;

/// Bytes of datagrams that QUIC holds after they arrived until they are
/// taken, beyond which it drops the oldest: what the socket holds. The
/// task that takes them only waits while the receiver falls behind.
const DATAGRAM_RECEIVE_BUFFER: usize = RECEIVE_BUFFER;

/// The same, for a side that accepts no unreliable message: room for a
/// datagram to arrive and be refused.
const REFUSED_DATAGRAM_BUFFER: usize = 4 * 1024;

/// How an end that accepts messages within `limits` runs QUIC.
///
/// What its peer may send before any of it is taken follows from the
/// limits. Without that a peer could have megabytes held for it by sending
/// what nobody will ever read: on streams it never names, or to a host that
/// has not accepted it yet.
pub(super) fn transport(limits: ReceiveLimits) -> Arc<TransportConfig> {
    transport_within(limits, None)
}

/// The same over a path of which it is known that it lets no more through than
/// `ceiling` bytes a second, if it is: how much that is need not be found out
/// by sending too much.
pub(super) fn transport_within(
    limits: ReceiveLimits,
    ceiling: Option<u64>,
) -> Arc<TransportConfig> {
    // A whole reliable message on the one stream there is. A stream that
    // holds a whole message lets it be sent at once, instead of a round
    // trip at a time while its reader makes room.
    let window = u64::try_from(limits.reliable)
        .unwrap_or(u64::MAX)
        .saturating_add(FRAMING);
    let datagrams = if limits.unreliable == 0 {
        REFUSED_DATAGRAM_BUFFER
    } else {
        DATAGRAM_RECEIVE_BUFFER
    };

    let mut transport = TransportConfig::default();
    transport
        .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(IDLE_TIMEOUT_MILLIS))))
        .keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
        .stream_receive_window(flow_window(window))
        .receive_window(flow_window(window))
        // Also what a side must hold to send any: a side that accepts no
        // unreliable message still sends them.
        .datagram_receive_buffer_size(Some(datagrams))
        .datagram_send_buffer_size(DATAGRAM_SEND_BUFFER)
        .max_concurrent_uni_streams(VarInt::from_u32(MAX_CONCURRENT_STREAMS))
        // Every stream of this transport is unidirectional.
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        // Datagrams the size of QUIC's least, which every path carries.
        // A path whose larger packets QUIC found would take them back on a
        // burst of losses, and a message cut for them would lose every
        // datagram that waited, and every repair of it (ADR 0037).
        .mtu_discovery_config(None)
        .congestion_controller_factory(Arc::new(ThroughStandstills(Arc::new(
            RealTimeControllers { ceiling },
        ))));
    Arc::new(transport)
}

/// `bytes` as a flow-control window, or the largest window QUIC has.
fn flow_window(bytes: u64) -> VarInt {
    VarInt::from_u64(bytes).unwrap_or(VarInt::MAX)
}
