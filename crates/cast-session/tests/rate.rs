//! A host that follows what its connection carries, over a link of a
//! chosen rate on the loopback interface.
//!
//! The encoder is a double that keeps to the bitrate it is told: what it
//! makes of a frame is as large as the bitrate allows a frame. Without rate
//! control a link narrower than the stream leaves frames out; with it, the
//! frames get smaller.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::{CodecError, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_impair::{Conditions, Relay, Way};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_session::{ClientPipeline, HostPipeline, HostSummary, SessionError, StopSignal};
use cast_transport::backend::quic::{self, Identity, QuicListener};
use cast_transport::{Connection, Delivery, Received};

use crate::common::{Background, PATIENCE, in_background};

/// What the encoder is made for: the most the stream may take.
const MOST: u32 = 8_000_000;
const FRAME_RATE: NonZeroU32 = NonZeroU32::new(60).unwrap();
/// What a frame takes at the most.
const LARGEST_FRAME: usize = (MOST / 8 / FRAME_RATE.get()) as usize;

/// A link of 2 Mbit/s, 40 ms there and back, with a queue of its own.
const NARROW: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(250_000).unwrap(),
    delay: Duration::from_millis(20),
    queue_bytes: 128 * 1024,
    loss: None,
};

/// A link of 40 Mbit/s: room for the stream at its most, five times over.
const WIDE: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(5_000_000).unwrap(),
    ..NARROW
};

/// An encoder that keeps to the bitrate it is told: each frame takes what
/// a second takes divided by the frames a second it is told of.
struct KeepsToTheRate {
    target: Target,
    keyframe_wanted: bool,
}

impl Encoder for KeepsToTheRate {
    fn codec(&self) -> Codec {
        Codec::Hevc
    }

    fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let bytes = self.target.bitrate.get() / 8 / self.target.frame_rate;
        Ok(EncodedFrame {
            codec: Codec::Hevc,
            keyframe: std::mem::take(&mut self.keyframe_wanted),
            pts: frame.pts(),
            data: vec![0; usize::try_from(bytes.max(1)).unwrap()].into(),
        })
    }

    fn can_refine(&self) -> bool {
        false
    }

    fn target(&self) -> Option<Target> {
        Some(self.target)
    }

    fn retarget(&mut self, target: Target) {
        self.target = target;
    }
}

/// A frame that arrived: how long after the start, and how large.
#[derive(Debug, Clone, Copy)]
struct Arrival {
    at: Duration,
    bytes: usize,
}

/// More frames than any of these streams sends.
const MOST_RECORDED: usize = 10_000;

/// A stream of a host to a client that records what arrives, through a
/// relay in `conditions` that also lets through no more than what
/// `policed` says, in bytes a second, towards the client: none while it
/// is zero.
struct Stream {
    started: Instant,
    stop: StopSignal,
    host: Background<Result<HostSummary, SessionError>>,
    client: Background<Vec<Arrival>>,
    _relay: Relay,
}

impl Stream {
    fn through(conditions: Conditions, policed: &Arc<AtomicU64>) -> Self {
        let identity = Identity::generate().unwrap();
        let localhost = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut listener =
            QuicListener::bind(localhost, &identity, HostPipeline::RECEIVE_LIMITS).unwrap();
        let relay = Relay::filtered(
            localhost,
            listener.local_address(),
            conditions,
            policer(Arc::clone(policed)),
        )
        .unwrap();

        let fingerprint = identity.fingerprint();
        let limits = ClientPipeline::RECEIVE_LIMITS;
        let connection = quic::connect([relay.address()], fingerprint, limits).unwrap();
        let started = Instant::now();
        let client = in_background(move || arrivals(connection, started));
        let connection = listener.accept(PATIENCE).expect("no client arrived");
        let stop = StopSignal::new();
        let host = in_background({
            let stop = stop.clone();
            move || host(connection).run(&stop)
        });
        Self {
            started,
            stop,
            host,
            client,
            _relay: relay,
        }
    }

    /// Ends the stream once it has run for `time`, and returns what the
    /// host did and what arrived.
    fn after(self, time: Duration) -> (HostSummary, Vec<Arrival>) {
        std::thread::sleep(time.saturating_sub(self.started.elapsed()));
        self.stop.request();
        let summary = self.host.finished().unwrap();
        (summary, self.client.finished())
    }
}

/// A host that streams a source of 60 frames a second through an encoder
/// that keeps to the rate.
fn host(connection: Connection) -> HostPipeline {
    let config = SyntheticConfig {
        size: common::SIZE,
        frame_rate: FRAME_RATE,
        frame_limit: None,
    };
    let capturer = SyntheticCapturer::new(config).unwrap();
    let encoder = KeepsToTheRate {
        target: Target {
            bitrate: NonZeroU32::new(MOST).unwrap(),
            frame_rate: FRAME_RATE,
        },
        keyframe_wanted: false,
    };
    HostPipeline::new(Box::new(capturer), vec![Box::new(encoder)], connection)
}

/// Lets through towards the client no more than `policed` bytes a second,
/// beyond a burst of a few packets, while it is not zero: what a link that
/// drops what it has no room for does.
fn policer(policed: Arc<AtomicU64>) -> impl Fn(Way, &[u8]) -> bool + Send + Sync {
    const BURST: f64 = 16_000.0;
    let bucket = Mutex::new((BURST, Instant::now()));
    move |way, datagram| {
        let rate = policed.load(Ordering::Relaxed);
        let mut bucket = bucket.lock().unwrap_or_else(PoisonError::into_inner);
        let (tokens, filled) = &mut *bucket;
        let now = Instant::now();
        let rate = f64::from(u32::try_from(rate).unwrap());
        *tokens = (*tokens + rate * now.duration_since(*filled).as_secs_f64()).min(BURST);
        *filled = now;
        if way == Way::ToHost || rate == 0.0 {
            return true;
        }
        let len = f64::from(u32::try_from(datagram.len()).unwrap());
        let fits = *tokens >= len;
        if fits {
            *tokens -= len;
        }
        fits
    }
}

/// Greets as a client that shows HEVC, and records every frame that
/// arrives until the host ends the stream.
fn arrivals(mut connection: Connection, started: Instant) -> Vec<Arrival> {
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Hevc],
    };
    connection
        .sender
        .send(Delivery::Reliable, greeting.encode())
        .unwrap();
    let mut arrived = Vec::new();
    loop {
        match connection.receiver.recv(PATIENCE).unwrap() {
            Received::Message(bytes, _) => {
                if let Message::Video(video) = Message::decode(bytes).unwrap() {
                    assert!(arrived.len() < MOST_RECORDED, "the stream did not end");
                    arrived.push(Arrival {
                        at: started.elapsed(),
                        bytes: video.frame.data.len(),
                    });
                }
            }
            Received::Ended => return arrived,
            Received::TimedOut => panic!("nothing arrived in {PATIENCE:?}"),
        }
    }
}

/// The frames that arrived from `from` until `to` after the start: how
/// many, and how large on average.
fn between(arrived: &[Arrival], from: Duration, to: Duration) -> (usize, usize) {
    let frames: Vec<usize> = arrived
        .iter()
        .filter(|arrival| (from..to).contains(&arrival.at))
        .map(|arrival| arrival.bytes)
        .collect();
    let average = frames.iter().sum::<usize>() / frames.len().max(1);
    (frames.len(), average)
}

#[test]
fn on_a_link_narrower_than_the_stream_the_frames_get_smaller_and_are_not_left_out() {
    let unpoliced = Arc::new(AtomicU64::new(0));
    let stream = Stream::through(NARROW, &unpoliced);

    let (summary, arrived) = stream.after(Duration::from_secs(4));

    // The link has room for a frame in four at the most. Once the host has
    // found what it carries, nearly every frame goes, and it is smaller:
    // a share of 2 Mbit/s is 4 kB a frame or less.
    let last = Duration::from_millis(1_500);
    let (frames, average) = between(&arrived, Duration::from_millis(2_500), Duration::MAX);
    let expected = 60 * last.as_millis() / 1_000;
    assert!(
        frames * 10 >= usize::try_from(expected).unwrap() * 6,
        "{frames} frames arrived in the last {last:?}, of {expected}; {summary:?}"
    );
    assert!(
        average * 3 <= LARGEST_FRAME,
        "a frame took {average} bytes, of {LARGEST_FRAME} at the most"
    );
}

#[test]
fn the_stream_takes_the_room_back_when_the_link_widens() {
    // 1.5 Mbit/s for the first seconds: a frame of 3 kB at the most.
    const NARROW_RATE: u64 = 187_500;
    let narrowest_frame = usize::try_from(NARROW_RATE).unwrap() / 60;
    let policed = Arc::new(AtomicU64::new(NARROW_RATE));
    let stream = Stream::through(WIDE, &policed);
    let narrow_until = Duration::from_millis(2_500);
    std::thread::sleep(narrow_until);
    policed.store(0, Ordering::Relaxed);

    let (summary, arrived) = stream.after(Duration::from_millis(6_500));

    let (_, narrow) = between(&arrived, Duration::from_millis(2_000), narrow_until);
    let (frames, wide) = between(&arrived, Duration::from_millis(6_000), Duration::MAX);
    assert!(
        narrow * 2 <= LARGEST_FRAME,
        "a frame took {narrow} bytes while the link was narrow; {summary:?}"
    );
    // Four seconds after, the stream takes half as much again as the
    // narrow link carried at the most. Where the machine is not busy it
    // is back at the most it may take.
    assert!(
        wide * 2 >= 3 * narrowest_frame && wide > narrow && frames >= 15,
        "frames of {wide} bytes arrived after the link widened, {frames} of them, \
         and of {narrow} before"
    );
}
