//! End-to-end checks of a client whose decoder is slower than its stream:
//! it tells its host how many frames it decodes, and its host sends it no
//! more.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::{NonZeroU16, NonZeroU32, NonZeroUsize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_capture::Capturer;
use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig};
use cast_codec::{CodecError, Decoder, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame, PixelFormat, Size};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::backend::null::NullRenderer;
use cast_session::{ClientPipeline, ClientSummary, HostPipeline, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Delivery, Received};

use crate::common::{
    Arrived, Background, BatchingHost, Crossed, SIZE, before_now, eventually, in_background,
    next_message, video_frame, watched,
};

const MS: Duration = Duration::from_millis(1);
const FRAME_RATE: NonZeroU32 = NonZeroU32::new(60).unwrap();

/// What a decoder of 40 frames a second, 25 ms a frame, asks for at the
/// most: nine tenths of it. A machine that is slow makes it ask for less.
const SLOW: Duration = Duration::from_millis(25);
const ASKED_OF_SLOW: u16 = 36;

/// Longer ago than a client lets a frame wait for its decoder.
const LONG_AGO: Duration = Duration::from_secs(1);

/// A decoder of H.264 that takes as long over every frame as the test
/// says, makes the same small picture of each, and notes when it was given
/// which.
struct Sleeps {
    /// Microseconds it takes over a frame.
    each: Arc<AtomicU64>,
    decoded: Arc<Mutex<Vec<Duration>>>,
}

impl Decoder for Sleeps {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        thread::sleep(Duration::from_micros(self.each.load(Ordering::Relaxed)));
        let mut decoded = self.decoded.lock().unwrap();
        assert!(
            decoded.len() < 10_000,
            "the pipeline went on decoding after its test was over"
        );
        decoded.push(frame.pts);
        let picture =
            Frame::from_packed(Size::new(1, 1), PixelFormat::Bgrx8, vec![0; 4], frame.pts);
        Ok(Some(picture?))
    }
}

/// An encoder of H.264 that keeps to the target it is told: each frame
/// takes what a second takes divided by the frames a second it is told of.
/// Only a frame that was asked to be is a keyframe.
struct KeepsToTheRate {
    target: Target,
    keyframe_wanted: bool,
}

impl KeepsToTheRate {
    fn made_for(bitrate: u32) -> Box<dyn Encoder> {
        Box::new(Self {
            target: Target {
                bitrate: NonZeroU32::new(bitrate).unwrap(),
                frame_rate: FRAME_RATE,
            },
            keyframe_wanted: false,
        })
    }
}

impl Encoder for KeepsToTheRate {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let bytes = self.target.bitrate.get() / 8 / self.target.frame_rate;
        Ok(EncodedFrame {
            codec: Codec::H264,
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

/// The capture source of these tests: the test pattern at 60 frames a
/// second, `frames` of it or without end.
fn source(frames: Option<u64>) -> SyntheticCapturer {
    let config = SyntheticConfig {
        size: SIZE,
        frame_rate: FRAME_RATE,
        frame_limit: frames,
    };
    SyntheticCapturer::new(config).unwrap()
}

fn hello(codecs: Vec<Codec>) -> Message {
    Message::Hello {
        version: PROTOCOL_VERSION,
        codecs,
    }
}

/// The frames numbered `sequences` of a stream of 60 frames a second, the
/// first a keyframe, which all arrived at `arrived`.
fn frames(sequences: std::ops::Range<u64>, arrived: Instant) -> Vec<Arrived> {
    let first = sequences.start;
    sequences
        .map(|sequence| {
            video_frame(
                Codec::H264,
                sequence,
                sequence == first,
                pts_of(sequence),
                arrived,
            )
        })
        .collect()
}

/// When the frame numbered `sequence` of a stream of 60 frames a second was
/// captured.
fn pts_of(sequence: u64) -> Duration {
    Duration::from_secs(sequence) / FRAME_RATE.get()
}

/// A client whose decoder takes `each` over a frame, greeted by the host
/// the test plays for it; and the timestamps of the frames it decodes.
struct Greeted {
    host: BatchingHost,
    client: Background<Result<ClientSummary, SessionError>>,
    decoded: Arc<Mutex<Vec<Duration>>>,
}

impl Greeted {
    fn decoding_in(each: Duration) -> Self {
        let (mut host, connection) = BatchingHost::with_client();
        let decoded = Arc::new(Mutex::new(Vec::new()));
        let sleeps = Sleeps {
            each: Arc::new(AtomicU64::new(u64::try_from(each.as_micros()).unwrap())),
            decoded: Arc::clone(&decoded),
        };
        let client = in_background(move || {
            ClientPipeline::new(connection, vec![Box::new(sleeps)], Box::new(NullRenderer))
                .run(&StopSignal::new())
        });
        host.hand(vec![(hello(vec![Codec::H264]).encode(), Instant::now())]);
        assert!(matches!(
            next_message(&mut host.hears),
            Some(Message::Hello { .. })
        ));
        Self {
            host,
            client,
            decoded,
        }
    }

    /// What the client says next, its pings aside.
    fn says(&mut self) -> Option<Message> {
        next_message(&mut self.host.hears)
    }

    /// Ends the stream, once the client has said nothing more than its
    /// pings. Returns how it ended, and the numbers of the frames it
    /// decoded.
    fn closed_having_said_nothing_more(self) -> (ClientSummary, Vec<u128>) {
        let mut hears = self.host.close();
        let summary = self.client.finished().unwrap();
        while let Ok(Received::Message(bytes, _)) = hears.receiver.recv(Duration::ZERO) {
            let said = Message::decode(bytes).unwrap();
            assert!(matches!(said, Message::Ping { .. }), "it said {said:?}");
        }
        // Stamped to the microsecond on the way: rounded to the frame.
        let number =
            |pts: &Duration| (pts.as_micros() * u128::from(FRAME_RATE.get()) + 500_000) / 1_000_000;
        let decoded = self.decoded.lock().unwrap().iter().map(number).collect();
        (summary, decoded)
    }
}

#[test]
fn a_client_whose_decoder_is_slower_than_its_stream_says_so_once_and_catches_up_anew() {
    let mut client = Greeted::decoding_in(SLOW);

    // Behind before it has decoded anything: it catches up, and has
    // nothing to say of its decoder.
    client.host.hand(frames(0..16, before_now(LONG_AGO)));
    assert_eq!(client.says(), Some(Message::KeyframeRequest));

    // Behind again within a second of the stream: it decodes in order
    // meanwhile, until it has measured its decoder by eight frames, the
    // keyframe aside. It decodes fewer than arrive, so it says how many it
    // is to be sent, and catches up at once with what waits from before.
    client.host.hand(frames(16..49, before_now(LONG_AGO)));
    let Some(Message::DecodeRate { most: Some(most) }) = client.says() else {
        panic!("the client did not say how many frames it decodes");
    };
    assert!(most.get() <= ASKED_OF_SLOW, "it asked for {most}");
    // It has every frame before those it left out: one independent of
    // them will do.
    assert_eq!(client.says(), Some(Message::Missing { since: 25 }));

    let (summary, decoded) = client.closed_having_said_nothing_more();
    assert_eq!(decoded, (16..25).collect::<Vec<_>>());
    assert_eq!(summary.frames_lost, 0);
}

#[test]
fn a_client_behind_with_a_decoder_that_keeps_up_with_its_stream_says_nothing_of_it() {
    let mut client = Greeted::decoding_in(MS);
    // Its decoder is timed by the frames it keeps up with: four at a time,
    // never as far apart in the stream as it lets itself fall behind.
    for first in (0..40).step_by(4) {
        let mut batch = frames(first..first + 4, Instant::now());
        if first > 0 {
            batch[0] = video_frame(Codec::H264, first, false, pts_of(first), Instant::now());
        }
        client.host.hand(batch);
        let decoded = usize::try_from(first + 4).unwrap();
        assert!(eventually(
            || client.decoded.lock().unwrap().len() == decoded
        ));
    }

    // Behind as a machine that paused is: the frames arrived a second
    // before the client could look at them.
    client.host.hand(frames(40..80, before_now(LONG_AGO)));
    assert_eq!(client.says(), Some(Message::Missing { since: 40 }));

    let (summary, decoded) = client.closed_having_said_nothing_more();
    assert_eq!(decoded, (0..40).collect::<Vec<_>>());
    assert_eq!(summary.frames_lost, 0);
}

#[test]
fn a_host_sends_a_client_no_more_frames_than_it_decodes_and_gives_each_a_larger_share() {
    const SOURCE_FRAMES: u64 = 120;
    const BITRATE: u32 = 8_000_000;
    const MOST: u16 = 20;
    let (host, mut client) = loopback::pair(NonZeroUsize::new(1_024).unwrap());
    // Said before the host has sent anything: it holds from the first
    // frame on.
    let said = [
        hello(vec![Codec::H264]),
        Message::DecodeRate {
            most: NonZeroU16::new(MOST),
        },
    ];
    for message in said {
        client
            .sender
            .send(Delivery::Reliable, message.encode())
            .unwrap();
    }
    let encoder = KeepsToTheRate::made_for(BITRATE);
    let host = HostPipeline::new(Box::new(source(Some(SOURCE_FRAMES))), vec![encoder], host);
    let host = in_background(move || host.run(&StopSignal::new()));

    let mut frames = Vec::new();
    while let Some(message) = next_message(&mut client) {
        if let Message::Video(packet) = message {
            frames.push((packet.sent, packet.frame.data.len()));
        }
    }
    let summary = host.finished().unwrap();

    assert_eq!(summary.frames_sent, u64::try_from(frames.len()).unwrap());
    assert_eq!(summary.frames_sent + summary.frames_skipped, SOURCE_FRAMES);
    // No more than 20 a second, by when they were sent: two may go close
    // together where the first waited for the host to look again.
    let span = frames.last().unwrap().0.saturating_sub(frames[0].0);
    let at_most = span.as_millis() * u128::from(MOST) / 1_000 + 2;
    assert!(
        frames.len() <= usize::try_from(at_most).unwrap(),
        "sent {} frames in {span:?}",
        frames.len()
    );
    // Each frame is given what a second takes divided by 20, three times
    // what it would be given of a stream of 60.
    let share = usize::try_from(BITRATE / 8 / u32::from(MOST)).unwrap();
    assert!(
        frames.iter().all(|&(_, bytes)| bytes == share),
        "frames of {:?} bytes",
        frames.iter().map(|&(_, bytes)| bytes).collect::<Vec<_>>()
    );
}

/// How many times the stream of a slow decoder is run before its test
/// gives up, while this machine holds it up for longer than
/// [`PAUSE_LIMIT`].
const ATTEMPTS: usize = 3;

/// The longest this machine may hold a run up and still have it count: a
/// client held up for longer than its bound, 100 ms, falls behind.
const PAUSE_LIMIT: Duration = Duration::from_millis(50);

/// How long after a client said what it decodes its host is taken to have
/// heard, and the frames sent before to have come and gone.
const SETTLING: Duration = Duration::from_millis(500);

/// What a client with a decoder that is slow, then fast, saw of its stream.
struct Run {
    /// When the host's clock read zero.
    epoch: Instant,
    /// The frames that reached the client.
    frames: Vec<Crossed>,
    /// What the client said, and when.
    said: Vec<(Instant, Message)>,
    /// The timestamps of the frames the client decoded.
    decoded: Vec<Duration>,
    /// When the decoder got fast.
    fast_from: Instant,
    /// When the run ended.
    ended: Instant,
    /// The longest this machine held the run up.
    longest_pause: Duration,
}

impl Run {
    /// A host of the test pattern at 60 frames a second and a client
    /// whose decoder takes 25 ms over a frame, for two seconds after it
    /// said so, and a millisecond after that.
    fn slow_then_fast() -> Self {
        let pauses = Pauses::watch();
        let (host, client) = loopback::pair(NonZeroUsize::new(1_024).unwrap());
        let (client, crossings) = watched(client);
        let capturer = source(None);
        let epoch = capturer.epoch();
        let stop = StopSignal::new();
        let host = {
            let host = HostPipeline::new(
                Box::new(capturer),
                vec![KeepsToTheRate::made_for(8_000_000)],
                host,
            );
            let stop = stop.clone();
            in_background(move || host.run(&stop))
        };
        let each = Arc::new(AtomicU64::new(u64::try_from(SLOW.as_micros()).unwrap()));
        let decoded = Arc::new(Mutex::new(Vec::new()));
        let sleeps = Sleeps {
            each: Arc::clone(&each),
            decoded: Arc::clone(&decoded),
        };
        let client = in_background(move || {
            ClientPipeline::new(client, vec![Box::new(sleeps)], Box::new(NullRenderer))
                .run(&StopSignal::new())
        });

        let said_most = |most: fn(Option<NonZeroU16>) -> bool| {
            eventually(|| {
                crossings.said().iter().any(
                    |(_, message)| matches!(message, Message::DecodeRate { most: said } if most(*said)),
                )
            })
        };
        assert!(
            said_most(|most| most.is_some()),
            "the client never said how many frames it decodes"
        );
        thread::sleep(2_000 * MS);
        each.store(1_000, Ordering::Relaxed);
        let fast_from = Instant::now();
        assert!(
            said_most(|most| most.is_none()),
            "the client never said that it takes every frame"
        );
        thread::sleep(1_500 * MS);
        stop.request();
        let ended = Instant::now();
        host.finished().unwrap();
        client.finished().unwrap();

        let decoded = decoded.lock().unwrap().clone();
        Self {
            epoch,
            frames: crossings.frames(),
            said: crossings.said(),
            decoded,
            fast_from,
            ended,
            longest_pause: pauses.longest(),
        }
    }

    /// When the client said what is first among `said` that `which` picks.
    fn when_it_said(&self, which: impl Fn(&Message) -> bool) -> (Instant, Message) {
        self.said
            .iter()
            .find(|(_, message)| which(message))
            .cloned()
            .unwrap()
    }

    /// The frames sent from `from` until `to`.
    fn sent_between(&self, from: Instant, to: Instant) -> Vec<Crossed> {
        let sent_at = |frame: &Crossed| self.epoch + frame.sent;
        self.frames
            .iter()
            .filter(|frame| (from..to).contains(&sent_at(frame)))
            .copied()
            .collect()
    }

    /// The keyframes the client asked for from `from` until `to`.
    fn keyframes_asked_between(&self, from: Instant, to: Instant) -> usize {
        self.said
            .iter()
            .filter(|(at, message)| {
                (from..to).contains(at) && matches!(message, Message::KeyframeRequest)
            })
            .count()
    }

    /// What is wrong with the run, if anything.
    fn check(&self) -> Result<(), String> {
        let (limited_at, first) =
            self.when_it_said(|message| matches!(message, Message::DecodeRate { .. }));
        let Message::DecodeRate { most: Some(most) } = first else {
            return Err(format!("the client first said {first:?}"));
        };
        if most.get() > ASKED_OF_SLOW {
            return Err(format!("the client asked for {most} frames a second"));
        }

        // Sent what it decodes, it keeps up: it decodes every frame, and
        // asks for no keyframe.
        let (from, to) = (limited_at + SETTLING, self.fast_from);
        let limited = self.sent_between(from, to);
        let millis = to.saturating_duration_since(from).as_millis();
        let most_sent = millis * u128::from(most.get()) / 1_000 + 2;
        if limited.len() > usize::try_from(most_sent).unwrap() {
            return Err(format!(
                "{} frames were sent in {millis} ms to a client that asked for {most} a second",
                limited.len()
            ));
        }
        let left_out: Vec<u64> = limited
            .iter()
            .filter(|frame| !self.decoded.contains(&frame.pts))
            .map(|frame| frame.sequence)
            .collect();
        if !left_out.is_empty() {
            return Err(format!(
                "frames {left_out:?} were not decoded while the decoder was sent what it decodes"
            ));
        }
        let asked = self.keyframes_asked_between(from, to);
        if asked > 0 {
            return Err(format!(
                "{asked} keyframes were asked for while the decoder was sent what it decodes"
            ));
        }

        // Fast again, it is sent every frame of the source.
        let (all_at, _) =
            self.when_it_said(|message| matches!(message, Message::DecodeRate { most: None }));
        let (from, to) = (all_at + SETTLING, self.ended);
        let all = self.sent_between(from, to);
        let millis = to.saturating_duration_since(from).as_millis();
        let fewest = millis * 50 / 1_000;
        if all.len() < usize::try_from(fewest).unwrap() {
            return Err(format!(
                "{} frames were sent in {millis} ms once the client took every frame",
                all.len()
            ));
        }
        let asked = self.keyframes_asked_between(from, to);
        if asked > 0 {
            return Err(format!(
                "{asked} keyframes were asked for once the decoder was fast"
            ));
        }
        Ok(())
    }
}

#[test]
fn a_slow_decoder_is_sent_what_it_decodes_and_every_frame_again_once_it_is_fast() {
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let run = Run::slow_then_fast();
        let Err(failure) = run.check() else {
            return;
        };
        let pause = run.longest_pause;
        failures.push(format!(
            "{failure}, and the machine held the run up for {pause:?}"
        ));
        if pause <= PAUSE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

/// A thread that sees how long this machine holds it up: it sleeps for a
/// millisecond at a time and notes how late it wakes.
struct Pauses {
    watching: Arc<AtomicBool>,
    thread: JoinHandle<Duration>,
}

impl Pauses {
    fn watch() -> Self {
        const TICK: Duration = Duration::from_millis(1);
        let watching = Arc::new(AtomicBool::new(true));
        let thread = {
            let watching = Arc::clone(&watching);
            thread::spawn(move || {
                let mut longest = Duration::ZERO;
                while watching.load(Ordering::Relaxed) {
                    let asleep = Instant::now();
                    thread::sleep(TICK);
                    longest = longest.max(asleep.elapsed().saturating_sub(TICK));
                }
                longest
            })
        };
        Self { watching, thread }
    }

    /// Stops watching, and returns the longest the thread was held up.
    fn longest(self) -> Duration {
        self.watching.store(false, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}
