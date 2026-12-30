//! End-to-end checks of a client whose decoder falls behind its host: how
//! late it lets the picture get, and what that costs.
//!
//! Most tests here say when each frame arrived instead of waiting for it to
//! get old, so that what they check does not depend on how fast the
//! machine runs.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_codec::{CodecError, Decoder};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_session::{ClientPipeline, HostPipeline, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, MessageReceiver, Received, TransportError};

use crate::common::{
    Arrived, BatchingHost, NotingClient, OnlyGreets, RecordingRenderer, SIZE, before_now,
    eventually, in_background, start_host, video_frame, video_message, watched,
};

const MS: Duration = Duration::from_millis(1);
const KEY: bool = true;
const DELTA: bool = false;

/// Longer ago than a client lets a frame wait for its decoder, or for the
/// frames before it.
const LONG_AGO: Duration = Duration::from_secs(1);

/// The frames numbered `sequences` of a stream of `codec`, 20 ms apart in
/// the stream from `start`, the first one a keyframe if `keyed`, which all
/// arrived at `arrived`.
fn frames(
    codec: Codec,
    sequences: std::ops::Range<u64>,
    keyed: bool,
    start: Duration,
    arrived: Instant,
) -> Vec<Arrived> {
    let first = sequences.start;
    sequences
        .map(|sequence| {
            let after = 20 * MS * u32::try_from(sequence - first).unwrap();
            let keyframe = keyed && sequence == first;
            video_frame(codec, sequence, keyframe, start + after, arrived)
        })
        .collect()
}

impl NotingClient {
    /// Hands the client the frames numbered `sequences`, as [`frames`]
    /// makes them, which all arrived a second ago.
    fn hand_old(&self, sequences: std::ops::Range<u64>, keyed: bool, start: Duration) {
        let codec = self.codec;
        let arrived = before_now(LONG_AGO);
        self.host
            .hand(frames(codec, sequences, keyed, start, arrived));
    }
}

#[test]
fn a_client_that_falls_behind_leaves_out_what_waits_and_asks_for_a_keyframe() {
    let mut client = NotingClient::greeted(Codec::H264);

    // 140 ms of the stream, which waited a second for the decoder.
    client.hand_old(0..8, KEY, Duration::ZERO);
    client.asks_for_a_keyframe();
    client.hand_old(8..10, KEY, 160 * MS);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [160, 180]);
    // Left out, not lost: none of them went missing on the way.
    assert_eq!(summary.frames_lost, 0);
    assert_eq!(summary.frames_skipped + summary.frames_presented, 10);
    assert_eq!(said, []);
}

#[test]
fn a_client_that_falls_behind_goes_on_from_the_newest_frame_where_each_is_a_keyframe() {
    let client = NotingClient::greeted(Codec::Raw);
    let arrived = before_now(LONG_AGO);
    let stream = (0..8)
        .map(|sequence| {
            let pts = 20 * MS * u32::try_from(sequence).unwrap();
            video_frame(Codec::Raw, sequence, KEY, pts, arrived)
        })
        .collect();

    client.host.hand(stream);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [140]);
    assert_eq!((summary.frames_presented, summary.frames_skipped), (1, 7));
    assert_eq!(summary.frames_lost, 0);
    // It needed no keyframe it did not have.
    assert_eq!(said, []);
}

#[test]
fn frames_that_waited_long_are_decoded_while_none_waits_far_ahead_of_them() {
    let client = NotingClient::greeted(Codec::H264);

    // A second late, but with no more than 80 ms of the stream to catch up
    // on: leaving frames out would gain less than the bound.
    let arrived = before_now(LONG_AGO);
    let stream = (0..5)
        .map(|sequence| {
            let pts = 20 * MS * u32::try_from(sequence).unwrap();
            video_frame(Codec::H264, sequence, sequence == 0, pts, arrived)
        })
        .collect();
    client.host.hand(stream);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [0, 20, 40, 60, 80]);
    assert_eq!(summary.frames_lost, 0);
    // Some may have been replaced before the renderer was free.
    assert_eq!(summary.frames_skipped + summary.frames_presented, 5);
    assert_eq!(said, []);
}

#[test]
fn a_client_that_falls_behind_again_and_again_asks_for_keyframes_ever_more_rarely() {
    let mut client = NotingClient::greeted(Codec::H264);

    // Caught up at the frame stamped 140 ms.
    client.hand_old(0..8, KEY, Duration::ZERO);
    client.asks_for_a_keyframe();
    // Behind again before a second of the stream has gone by: it decodes
    // what waits, in order.
    client.hand_old(8..16, KEY, 400 * MS);
    assert!(
        eventually(|| client.decoded().len() == 8),
        "decoded {:?}",
        client.decoded()
    );
    // Behind again after a second: it catches up, and next time it will
    // wait for two. It has every frame before those it left out, so a
    // frame independent of them will do.
    client.hand_old(16..24, DELTA, 1_200 * MS);
    client.asks_for_one_independent_from(16);
    client.hand_old(24..32, KEY, 2_400 * MS);

    let (summary, decoded, said) = client.closed();
    let caught_up_once = [400, 420, 440, 460, 480, 500, 520, 540];
    let held_back = [2_400, 2_420, 2_440, 2_460, 2_480, 2_500, 2_520, 2_540];
    assert_eq!(decoded, [caught_up_once, held_back].concat());
    assert_eq!(said, []);
    assert_eq!(summary.frames_lost, 0);
    assert_eq!(summary.frames_skipped + summary.frames_presented, 32);
}

/// A decoder that takes its time over every frame, and counts them.
struct Slow {
    each: Duration,
    decoded: Arc<Mutex<u64>>,
}

impl Decoder for Slow {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        thread::sleep(self.each);
        *self.decoded.lock().unwrap() += 1;
        RawDecoder.decode(frame)
    }
}

#[test]
fn a_decoder_slower_than_its_host_is_given_the_newest_frames_and_shows_the_last() {
    // A host that captures a frame every 10 ms, for a decoder that takes
    // four times as long over each. Both only wait, so a machine that is
    // slow slows them alike. The client tells its host what it decodes
    // once it has fallen behind, and is sent fewer frames from then on.
    const SENT: u64 = 100;
    let (host, client) = loopback::pair(NonZeroUsize::new(16).unwrap());
    let (client, crossings) = watched(client);
    let config = SyntheticConfig {
        size: SIZE,
        frame_rate: NonZeroU32::new(100).unwrap(),
        frame_limit: Some(SENT),
    };
    let capturer = SyntheticCapturer::new(config).unwrap();
    let host = start_host(HostPipeline::new(
        Box::new(capturer),
        vec![Box::new(RawEncoder)],
        host,
    ));
    let decoded = Arc::new(Mutex::new(0));
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = in_background({
        let decoded = Arc::clone(&decoded);
        move || {
            let slow = Slow {
                each: 40 * MS,
                decoded,
            };
            ClientPipeline::new(client, vec![Box::new(slow)], Box::new(renderer))
                .run(&StopSignal::new())
        }
    });

    let host = host.finished().unwrap();
    let client = client.finished().unwrap();

    assert_eq!(host.frames_sent + host.frames_skipped, SENT);
    let decoded = *decoded.lock().unwrap();
    assert!(decoded < SENT, "every frame was decoded");
    assert_eq!(client.frames_lost, 0);
    assert_eq!(
        client.frames_presented + client.frames_skipped,
        host.frames_sent
    );
    let presented = presented.lock().unwrap();
    let last = presented.last().map(|frame| frame.pts);
    let last_sent = crossings.frames().last().map(|frame| frame.pts);
    assert_eq!(last, last_sent);
}

/// The receiving half of a connection whose next message is always a moment
/// away, as where a network thread fills a queue that was just emptied: who
/// does not wait at all finds nothing.
struct AMomentAway(Box<dyn MessageReceiver>);

impl MessageReceiver for AMomentAway {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        if timeout.is_zero() {
            return Ok(Received::TimedOut);
        }
        self.0.recv(timeout)
    }
}

#[test]
fn a_client_that_is_seconds_behind_when_its_host_closes_shows_the_stream_to_its_end() {
    let (host, connection) = BatchingHost::with_client();
    let connection = Connection {
        // Its host is gone by the time it first says something.
        sender: Box::new(OnlyGreets::default()),
        receiver: Box::new(AMomentAway(connection.receiver)),
        route: connection.route,
    };
    let slow = Slow {
        each: 600 * MS,
        decoded: Arc::default(),
    };
    let decoded = Arc::clone(&slow.decoded);
    let client = in_background(move || {
        let renderer = Box::new(RecordingRenderer::default());
        ClientPipeline::new(connection, vec![Box::new(slow)], renderer).run(&StopSignal::new())
    });

    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    host.hand(vec![(hello.encode(), Instant::now())]);
    for frame in 0..4 {
        host.hand(vec![(video_message(frame), Instant::now())]);
    }
    drop(host.close());

    // An error here would mean that a stream which came whole failed.
    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_lost, 0);
    assert!(*decoded.lock().unwrap() >= 2, "it was never behind");
}
