//! What a connection sends after nobody has answered for a while.
//!
//! When the network stands still for a moment, QUIC goes on sending until as
//! much is on its way as its window allows, and then sends nothing but a
//! probe, each after twice the time of the one before. Not even what the peer
//! says is acknowledged meanwhile, if something else waits to leave. So a
//! connection that works again is silent for as long as it was cut off, and its
//! peer takes it for dead: it is given up for a network that is long there
//! again (ADR 0091).
//!
//! So one packet may leave every so often although the window is full. The
//! first that is answered shows QUIC that those before it are lost, and with
//! that the window has room.
//!
//! And what was lost meanwhile says nothing of what the network carries. QUIC
//! takes a connection of which everything was lost for a while for one that sent
//! far too much, and has it begin again with next to nothing. A first connection
//! that carried a few beats a second is none, and it is the one that a stream
//! has to go on by at once.

use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use quinn::congestion::{Controller, ControllerFactory, ControllerMetrics};
use quinn_proto::RttEstimator;

/// How long nothing has been acknowledged when the network counts as standing
/// still, beside what a round trip takes. A peer that has something to
/// acknowledge does so within 25 ms.
const SILENCE: Duration = Duration::from_millis(100);

/// Between two packets that leave then: as often as a side says by each of
/// its ways that it is there.
const INTERVAL: Duration = Duration::from_millis(50);

/// Room for one packet and for none after it. QUIC sends no other that is
/// larger, and one only if less than the window is on its way with it.
const ONE_PACKET: u64 = 2 * 1_200;

/// The controllers that `inner` makes, each of which lets something leave
/// while nobody answers.
pub(super) struct ThroughStandstills<F>(pub(super) Arc<F>);

impl<F: ControllerFactory + Send + Sync + 'static> ControllerFactory for ThroughStandstills<F> {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(ThroughAStandstill {
            inner: Arc::clone(&self.0).build(now, mtu),
            on_its_way: 0,
            answered: now,
            sent: now,
            round_trip: Duration::ZERO,
        })
    }
}

/// A controller that does as `inner` while the peer answers. Whoever looks
/// into it finds that one.
struct ThroughAStandstill {
    inner: Box<dyn Controller>,
    /// Bytes that nobody has acknowledged, or more.
    on_its_way: u64,
    /// When something was last acknowledged, or sent when nothing was left to
    /// be: what is sent from then on is to be answered.
    answered: Instant,
    /// When a packet last left.
    sent: Instant,
    round_trip: Duration,
}

impl ThroughAStandstill {
    fn window_at(&self, now: Instant) -> u64 {
        let window = self.inner.window();
        let silent = now.saturating_duration_since(self.answered);
        let waited = now.saturating_duration_since(self.sent);
        if silent < SILENCE + self.round_trip || waited < INTERVAL {
            return window;
        }
        window.max(self.on_its_way + ONE_PACKET)
    }
}

impl Controller for ThroughAStandstill {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        if self.on_its_way == 0 {
            self.answered = now;
        }
        self.on_its_way += bytes;
        self.sent = now;
        self.inner.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &RttEstimator,
    ) {
        self.round_trip = rtt.get();
        self.inner.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        self.on_its_way = in_flight;
        self.answered = now;
        self.inner
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        _is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.on_its_way = self.on_its_way.saturating_sub(lost_bytes);
        // Lost packets like any others: if they were many, the rate goes down by
        // a step for each round trip in which some are.
        self.inner.on_congestion_event(now, sent, false, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.inner.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        self.window_at(Instant::now())
    }

    fn metrics(&self) -> ControllerMetrics {
        self.inner.metrics()
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self {
            inner: self.inner.clone_box(),
            ..*self
        })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self.inner.into_any()
    }
}

#[cfg(test)]
mod tests {
    use quinn::congestion::{NewReno, NewRenoConfig};

    use super::*;
    use crate::backend::quic::congestion::RealTimeController;

    const MS: Duration = Duration::from_millis(1);

    /// A controller that has just begun, and when.
    fn controller() -> (ThroughAStandstill, Instant) {
        let start = Instant::now();
        let inner = Arc::new(NewRenoConfig::default()).build(start, 1_200);
        let controller = ThroughAStandstill {
            inner,
            on_its_way: 0,
            answered: start,
            sent: start,
            round_trip: Duration::ZERO,
        };
        (controller, start)
    }

    /// How many packets leave in the second after `start`, looked at every
    /// millisecond, with as much on its way before as the window allows.
    fn left_in_a_second(controller: &mut ThroughAStandstill, start: Instant) -> usize {
        (0..1_000)
            .filter(|&ms| {
                let now = start + ms * MS;
                let leaves = controller.on_its_way + 1_200 < controller.window_at(now);
                if leaves {
                    controller.on_sent(now, 1_200, 0);
                }
                leaves
            })
            .count()
    }

    #[test]
    fn a_packet_leaves_now_and_then_while_nobody_answers() {
        let (mut controller, start) = controller();
        let window = controller.inner.window();
        controller.on_sent(start, window, 0);

        let left = left_in_a_second(&mut controller, start);

        // After the first tenth, one every 50 ms.
        assert_eq!(left, 18);
    }

    #[test]
    fn the_window_is_that_of_the_other_while_somebody_answers() {
        let (mut controller, start) = controller();
        let window = controller.inner.window();
        controller.on_sent(start, window, 0);

        for ms in 0..1_000 {
            let now = start + ms * MS;
            if ms % 100 == 99 {
                controller.on_end_acks(now, window, false, None);
            }
            assert_eq!(controller.window_at(now), window, "after {ms} ms");
        }
    }

    #[test]
    fn a_connection_that_said_nothing_for_long_waits_for_the_answer_to_what_it_says() {
        let (mut controller, start) = controller();
        let window = controller.inner.window();

        let later = start + 5_000 * MS;
        controller.on_sent(later, window, 0);

        assert_eq!(controller.window_at(later + 60 * MS), window);
        assert!(controller.window_at(later + 100 * MS) > window);
    }

    #[test]
    fn a_connection_that_lost_all_it_said_for_a_while_begins_with_what_it_carried() {
        let (mut controller, start) = controller();
        controller.inner = Box::new(RealTimeController::found(1_000_000));

        // The beats of two seconds.
        controller.on_congestion_event(start + 2_000 * MS, start, true, 40 * 60);

        let inside = Box::new(controller).into_any();
        let inside = inside.downcast::<RealTimeController>().unwrap();
        assert_eq!(inside.carried(), Some(8_000_000));
    }

    #[test]
    fn whoever_looks_into_it_finds_the_other() {
        let (controller, _) = controller();

        let inside = controller.clone_box().into_any();

        assert!(inside.downcast::<NewReno>().is_ok());
    }
}
