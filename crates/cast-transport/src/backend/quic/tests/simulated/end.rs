//! One end of a simulated connection: QUIC as this transport sets it up, and
//! a machine that may stand still.

use std::net::SocketAddr;
use std::ops::Range;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use quinn_proto::{Connection, ConnectionHandle, DatagramEvent, Endpoint, Event};

use super::chance::spell_at;
use super::way::Way;
use crate::backend::quic::congestion::RealTimeController;

/// How many packets QUIC is asked for at once, as `quinn` asks on Linux.
const TOGETHER: usize = 10;

/// What a timer waits for: tokio's go off on the millisecond after.
const TICK: Duration = Duration::from_millis(1);

pub(super) struct End {
    pub(super) endpoint: Endpoint,
    pub(super) connection: Option<(ConnectionHandle, Connection)>,
    pub(super) peer: SocketAddr,
    /// When its machine stands still.
    pub(super) pauses: Vec<Range<Instant>>,
}

impl End {
    /// When this end, asked for at `at`, gets to it.
    pub(super) fn awake(&self, at: Instant) -> Instant {
        spell_at(&self.pauses, at).map_or(at, |pause| pause.end)
    }

    /// When it has something to do: a packet of `from` arrives, or a timer of
    /// QUIC goes off.
    pub(super) fn wakes(&mut self, from: &Way) -> Option<Instant> {
        let packet = from.arriving.front().map(|(at, _)| *at);
        let timer = self
            .connection
            .as_mut()
            .and_then(|(_, connection)| connection.poll_timeout())
            .map(|at| at + TICK / 2);
        let first = packet.into_iter().chain(timer).min()?;
        Some(self.awake(first))
    }

    /// Takes what has arrived `from` its peer by `now`, does what is due, and
    /// answers `to` it. Returns the datagrams that came.
    pub(super) fn act(&mut self, now: Instant, from: &mut Way, to: &mut Way) -> Vec<Bytes> {
        while let Some(packet) = from.arrived(now) {
            self.take(now, &packet, to);
        }
        let Some((handle, connection)) = &mut self.connection else {
            return Vec::new();
        };
        if connection.poll_timeout().is_some_and(|at| at <= now) {
            connection.handle_timeout(now);
        }
        while let Some(event) = connection.poll_endpoint_events() {
            if let Some(event) = self.endpoint.handle_event(*handle, event) {
                connection.handle_event(event);
            }
        }
        while let Some(event) = connection.poll() {
            assert!(
                !matches!(event, Event::ConnectionLost { .. }),
                "the simulated connection ended: {event:?}"
            );
        }
        let came = std::iter::from_fn(|| connection.datagrams().recv()).collect();
        self.transmit(now, to);
        came
    }

    fn take(&mut self, now: Instant, packet: &[u8], to: &mut Way) {
        let mut answer = Vec::new();
        let packet = BytesMut::from(packet);
        let event = self
            .endpoint
            .handle(now, self.peer, None, None, packet, &mut answer);
        match event {
            Some(DatagramEvent::ConnectionEvent(_, event)) => {
                if let Some((_, connection)) = &mut self.connection {
                    connection.handle_event(event);
                }
            }
            Some(DatagramEvent::NewConnection(incoming)) => {
                let accepted = self.endpoint.accept(incoming, now, &mut answer, None);
                self.connection = accepted.ok();
            }
            Some(DatagramEvent::Response(transmit)) => to.take(now, &answer[..transmit.size]),
            None => {}
        }
    }

    /// Sends what QUIC lets out at `now`, and returns whether that was
    /// anything.
    pub(super) fn transmit(&mut self, now: Instant, to: &mut Way) -> bool {
        let Some((_, connection)) = &mut self.connection else {
            return false;
        };
        let mut sent = false;
        let mut packets = Vec::new();
        while let Some(transmit) = connection.poll_transmit(now, TOGETHER, &mut packets) {
            let size = transmit.segment_size.unwrap_or(transmit.size);
            for packet in packets[..transmit.size].chunks(size) {
                to.take(now, packet);
            }
            packets.clear();
            sent = true;
        }
        sent
    }

    /// The connection, once it is set up.
    pub(super) fn connected(&mut self) -> Option<&mut Connection> {
        let (_, connection) = self.connection.as_mut()?;
        (!connection.is_handshaking()).then_some(connection)
    }
}

/// The congestion controller of `connection` as it is now.
pub(super) fn controller_of(connection: &Connection) -> Box<RealTimeController> {
    let controller = connection.congestion_state().clone_box().into_any();
    controller.downcast().unwrap()
}
