//! What a host does with a connection, as `cast-session` does it: a screen
//! gives frames, one is held while the connection is congested and left out
//! when a newer one comes, and the encoder is asked for what the connection
//! carries.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::chance::below;
use super::end::{End, controller_of};
use super::way::Way;
use crate::backend::quic::datagrams::state_of;
use crate::backend::quic::outgoing::Given;
use crate::backend::quic::queueing::Queueing;

/// The most the stream is asked for, in bits a second.
pub(super) const MOST: u64 = 20_000_000;

/// How long the host waits before it looks again at a congested connection.
const LOOKS_AGAIN: Duration = Duration::from_millis(5);
/// How long a frame takes to encode.
const ENCODES_FOR: Duration = Duration::from_millis(3);
/// How long the connection has to have room before more is asked for.
const ROOM_FOR: Duration = Duration::from_secs(1);
/// The largest datagram, and the number that starts each.
const DATAGRAM: usize = 1_150;
const NUMBER: usize = 4;

/// How many frames a film shows before it is stopped: ten seconds.
const PLAYS_FOR: u64 = 240;

/// What a screen shows.
#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    /// A film: 24 frames a second, some many times as large as others.
    Film,
    /// A desktop at 60 frames a second, of which one in 40 changes much of
    /// the picture.
    Desktop,
    /// 60 frames a second of about one size.
    Steady,
    /// A film that is stopped after [`PLAYS_FOR`] frames: the same picture
    /// from then on, a few hundred bytes each time.
    Stopped,
    /// A film in a window, 60 frames a second: 3 Mbit/s, however much is
    /// asked for.
    Window,
}

impl Source {
    fn frames_a_second(self) -> u64 {
        match self {
            Self::Film | Self::Stopped => 24,
            Self::Desktop | Self::Steady | Self::Window => 60,
        }
    }

    /// The bytes of the frame numbered `number`, of an encoder asked for
    /// `asked` bits a second.
    fn size(self, number: u64, asked: u64) -> usize {
        let even = asked / 8 / self.frames_a_second();
        let size = match self {
            Self::Stopped if number >= PLAYS_FOR => 700,
            Self::Film | Self::Stopped => {
                let spread = below(100, number) * below(100, number + 1_000_000);
                (even / 5 + even * 3 * spread / 10_000).min(250_000)
            }
            Self::Desktop if number.is_multiple_of(40) => (even * 4).min(140_000),
            Self::Desktop => even * 3 / 20,
            Self::Window => even.min(6_250) * (50 + below(100, number)) / 100,
            Self::Steady => even * (90 + below(20, number)) / 100,
        };
        usize::try_from(size).unwrap().max(NUMBER)
    }
}

/// A frame that was sent.
#[derive(Debug)]
pub(super) struct Frame {
    pub(super) captured: Instant,
    /// Its datagrams that have yet to arrive.
    pub(super) missing: usize,
    pub(super) arrived: Option<Instant>,
}

pub(super) struct Host {
    source: Source,
    next_capture: Instant,
    /// When the frame that waits to be sent was captured.
    held: Option<Instant>,
    looks_at: Option<Instant>,
    /// When the frame being encoded is ready, and when it was captured.
    encoding: Option<(Instant, Instant)>,
    /// The datagrams that QUIC has not been given, and for the last one of a
    /// frame the bytes of all of them.
    outgoing: VecDeque<(Bytes, Option<u64>)>,
    given: Given,
    queueing: Queueing,
    /// Bits a second.
    asked: u64,
    room_since: Option<Instant>,
    pub(super) frames: Vec<Frame>,
    /// When each frame was captured that was left out.
    pub(super) skipped: Vec<Instant>,
    /// When the encoder was asked for less than the most, and how much.
    pub(super) lowered: Vec<(Instant, u64)>,
}

impl Host {
    /// A host whose screen shows `source` from `start` on.
    pub(super) fn new(source: Source, start: Instant) -> Self {
        Self {
            source,
            next_capture: start,
            held: None,
            looks_at: None,
            encoding: None,
            outgoing: VecDeque::new(),
            given: Given::default(),
            queueing: Queueing::default(),
            asked: MOST,
            room_since: None,
            frames: Vec::new(),
            skipped: Vec::new(),
            lowered: Vec::new(),
        }
    }

    /// When it has something to do.
    pub(super) fn wakes(&self) -> Instant {
        let ready = self.encoding.map(|(at, _)| at);
        let others = self.looks_at.into_iter().chain(ready);
        others.fold(self.next_capture, Instant::min)
    }

    /// When `end` goes on with what waits for it, if it stands still at `now`.
    pub(super) fn resumes(&self, now: Instant, end: &End) -> Option<Instant> {
        let at = end.awake(now);
        (at > now && !self.outgoing.is_empty()).then_some(at)
    }

    /// Does what is due at `now`, for the connection of `end`.
    pub(super) fn act(&mut self, now: Instant, end: &mut End) {
        if self.next_capture <= now {
            self.skipped.extend(self.held.replace(now));
            self.looks_at = Some(now);
            self.next_capture +=
                Duration::from_secs(1) / u32::try_from(self.source.frames_a_second()).unwrap();
        }
        if let Some((_, captured)) = self.encoding.take_if(|(at, _)| *at <= now) {
            self.send(captured);
            self.looks_at = self.held.map(|_| now);
        }
        if self.looks_at.take_if(|at| *at <= now).is_some() && self.encoding.is_none() {
            self.look(now, end);
        }
    }

    /// Cuts the next frame into datagrams, each of which starts with its
    /// number.
    fn send(&mut self, captured: Instant) {
        let number = self.frames.len();
        let size = self.source.size(u64::try_from(number).unwrap(), self.asked);
        let datagrams = size.div_ceil(DATAGRAM);
        for place in 1..=datagrams {
            let mut datagram = vec![0; DATAGRAM];
            datagram[..NUMBER].copy_from_slice(&u32::try_from(number).unwrap().to_le_bytes());
            let last = (place == datagrams).then(|| u64::try_from(datagrams * DATAGRAM).unwrap());
            self.outgoing.push_back((datagram.into(), last));
        }
        self.frames.push(Frame {
            captured,
            missing: datagrams,
            arrived: None,
        });
    }

    /// Takes note that `datagram` arrived at `now`.
    pub(super) fn arrived(&mut self, datagram: &[u8], now: Instant) {
        let number = u32::from_le_bytes(*datagram.first_chunk().unwrap());
        let frame = &mut self.frames[usize::try_from(number).unwrap()];
        frame.missing -= 1;
        if frame.missing == 0 {
            frame.arrived = Some(now);
        }
    }

    /// Gives QUIC what it has room for, while its machine runs.
    pub(super) fn feed(&mut self, now: Instant, end: &mut End, to: &mut Way) {
        if end.awake(now) > now {
            return;
        }
        loop {
            let Some(connection) = end.connected() else {
                return;
            };
            while let Some((datagram, last)) = self.outgoing.front() {
                if connection
                    .datagrams()
                    .send(datagram.clone(), false)
                    .is_err()
                {
                    break;
                }
                if let Some(bytes) = last {
                    self.given.left(*bytes, now);
                }
                self.outgoing.pop_front();
            }
            if !end.transmit(now, to) {
                return;
            }
        }
    }

    /// Looks at `now` whether the held frame may go.
    fn look(&mut self, now: Instant, end: &mut End) {
        let (Some(captured), Some(connection)) = (self.held, end.connected()) else {
            return;
        };
        let controller = controller_of(connection);
        self.follow(now, controller.carried());
        let waiting = u64::try_from(self.outgoing.len() * DATAGRAM).unwrap();
        let in_flight = |on_its_way| self.given.in_flight(now, on_its_way);
        let state = state_of(&controller, connection.rtt(), waiting, in_flight);
        if self.queueing.is_backed_up(state, now) {
            self.looks_at = Some(now + LOOKS_AGAIN);
        } else {
            self.held = None;
            self.encoding = Some((now + ENCODES_FOR, captured));
        }
    }

    /// Asks the encoder for what a connection that carries `carried` leaves
    /// it: down at once, and up by a fifth after a second with room.
    fn follow(&mut self, now: Instant, carried: Option<u64>) {
        let allowed = carried.map_or(MOST, |bits| (bits / 5 * 4).min(MOST));
        if carried.is_some_and(|bits| bits < self.asked) {
            self.asked = allowed;
        }
        if allowed <= self.asked {
            self.room_since = None;
        } else if now - *self.room_since.get_or_insert(now) >= ROOM_FOR {
            self.asked = (self.asked / 5 * 6).min(allowed);
            self.room_since = None;
        }
        if self.asked < MOST {
            self.lowered.push((now, self.asked));
        }
    }
}
