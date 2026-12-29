//! End-to-end checks: host and client pipelines connected in process.
//!
//! Where only one pipeline is under test, the test itself plays the other
//! side through the raw connection.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, test_pattern};
use cast_capture::{CaptureError, Captured, Capturer};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_codec::{CodecError, Decoder, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame, PixelFormat};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_render::backend::null::NullRenderer;
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{
    ClientPipeline, ClientSummary, HostPipeline, HostSummary, SessionError, StopSignal,
};
use cast_transport::backend::loopback;
use cast_transport::{
    Connection, Delivery, MessageReceiver, MessageSender, PromptSender, Received, Route,
    TransportError,
};

use crate::common::{
    Background, PATIENCE, Presented, RecordingRenderer, SIZE, assert_presented,
    assert_shows_the_stream, eventually, in_background, messages_until_the_close, next_message,
    start_client, start_host, start_stoppable_client, synthetic_capturer, synthetic_host,
    video_message,
};

const FRAME_COUNT: u64 = 5;
/// Room for a whole stream and its greeting and close, so that the
/// connection never looks congested to the host.
const ROOMY: NonZeroUsize = NonZeroUsize::new(16).unwrap();
/// Fills up after a greeting and two frames.
const CRAMPED: NonZeroUsize = NonZeroUsize::new(3).unwrap();

/// What the side played by the test does once it has said its part.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// Stays connected and says nothing more.
    Stays,
    /// Leaves with an orderly close.
    Closes,
    /// Leaves without a word, as a crashed process would.
    Vanishes,
}

/// Queues `messages` on `peer` and ends its sending half as `ending` says.
///
/// Returns what is left of the peer, which must stay alive while the
/// pipeline under test runs so that it has somebody to talk to.
fn script(peer: Connection, messages: &[Vec<u8>], ending: Ending) -> impl Sized {
    let Connection {
        mut sender,
        receiver,
        ..
    } = peer;
    for message in messages {
        sender.send(Delivery::Reliable, message.clone()).unwrap();
    }
    let sender = match ending {
        Ending::Stays => Some(sender),
        Ending::Closes => {
            sender.close().unwrap();
            Some(sender)
        }
        Ending::Vanishes => None,
    };
    (sender, receiver)
}

/// Room for every scripted message and the close that follows them.
fn capacity_for(messages: &[Vec<u8>]) -> NonZeroUsize {
    NonZeroUsize::MIN.saturating_add(messages.len())
}

/// Runs a client against a host that sends `messages` and ends as told.
fn client_outcome_with(
    messages: &[Vec<u8>],
    ending: Ending,
) -> Result<ClientSummary, SessionError> {
    let (host, client) = loopback::pair(capacity_for(messages));
    let _host = script(host, messages, ending);
    start_client(client, NullRenderer).finished()
}

fn client_outcome(messages: &[Vec<u8>]) -> Result<ClientSummary, SessionError> {
    client_outcome_with(messages, Ending::Closes)
}

/// A client that records what it presents, and the host the test plays for
/// it one frame at a time.
///
/// A client shows the newest frame it has, so a test that says which frames
/// are presented must not send the next before the last one was.
struct Watched {
    host: Connection,
    presented: Arc<Mutex<Vec<Presented>>>,
    client: Background<Result<ClientSummary, SessionError>>,
}

impl Watched {
    /// Starts the client and greets it.
    fn greeted() -> Self {
        let (mut host, client) = loopback::pair(ROOMY);
        let renderer = RecordingRenderer::default();
        let presented = Arc::clone(&renderer.presented);
        host.sender.send(Delivery::Reliable, greeting()).unwrap();
        Self {
            host,
            presented,
            client: start_client(client, renderer),
        }
    }

    /// Sends the frame at `index` and waits until the client has presented
    /// `shown` frames in all.
    fn send(&mut self, index: u64, shown: usize) {
        self.host
            .sender
            .send(Delivery::Reliable, video_message(index))
            .unwrap();
        assert!(
            eventually(|| self.presented.lock().unwrap().len() == shown),
            "after frame {index} the client had presented {} frames, not {shown}",
            self.presented.lock().unwrap().len()
        );
    }

    /// Closes the stream and returns what the client made of it.
    fn closed(mut self) -> (ClientSummary, Arc<Mutex<Vec<Presented>>>) {
        self.host.sender.close().unwrap();
        (self.client.finished().unwrap(), self.presented)
    }
}

/// A renderer that takes as long over each frame as the test wants.
struct Slow {
    recording: RecordingRenderer,
    /// Presenting a frame ends when something arrives here, or when the
    /// test has dropped the other end.
    go_on: mpsc::Receiver<()>,
}

impl Renderer for Slow {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        self.recording.present(frame)?;
        // Bounded, so that a test that never lets go fails instead of
        // hanging.
        let _ = self.go_on.recv_timeout(PATIENCE);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }
}

/// A decoder that tells the test about every frame it has decoded.
struct ReportsFrames {
    inner: RawDecoder,
    decoded: mpsc::Sender<()>,
}

impl Decoder for ReportsFrames {
    fn codec(&self) -> Codec {
        self.inner.codec()
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        let frame = self.inner.decode(frame)?;
        // Nobody is waiting if the test has already failed.
        let _ = self.decoded.send(());
        Ok(frame)
    }
}

/// A renderer with a window the test can close, as its user would.
#[derive(Default)]
struct Closable {
    recording: RecordingRenderer,
    closed: Arc<AtomicBool>,
    /// How often the pipeline has attended to it.
    attended: Arc<AtomicU32>,
}

impl Renderer for Closable {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        self.recording.present(frame)
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        self.attended.fetch_add(1, Ordering::Relaxed);
        Ok(if self.closed.load(Ordering::Relaxed) {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }
}

/// The receiving half of a client that greets and then says nothing, or
/// leaves once its host has tried to send it a frame.
struct QuietClient {
    said: Option<Vec<u8>>,
    /// The frames its host has tried to send, if it leaves after the first.
    leaves_after: Option<Arc<AtomicU32>>,
    waits_left: u32,
}

impl QuietClient {
    fn that_stays() -> Self {
        Self {
            said: Some(greeting()),
            leaves_after: None,
            // Far more than any test needs, so that a host that never stops
            // asking fails its test instead of running for ever.
            waits_left: 100_000,
        }
    }

    fn that_leaves_after(frames_tried: &Arc<AtomicU32>) -> Self {
        Self {
            leaves_after: Some(Arc::clone(frames_tried)),
            ..Self::that_stays()
        }
    }
}

impl MessageReceiver for QuietClient {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        if let Some(message) = self.said.take() {
            return Ok(Received::Message(message, Instant::now()));
        }
        self.waits_left = self
            .waits_left
            .checked_sub(1)
            .expect("the host went on asking a client that says nothing");
        if let Some(tried) = &self.leaves_after
            && tried.load(Ordering::Relaxed) > 0
        {
            return Ok(Received::Ended);
        }
        thread::sleep(timeout);
        Ok(Received::TimedOut)
    }
}

/// The sending half of a connection that takes the greeting and then does
/// to every frame what the test says.
struct ScriptedLink {
    congested: bool,
    /// What sending a frame fails with.
    refusal: fn() -> TransportError,
    frames_tried: Arc<AtomicU32>,
}

impl MessageSender for ScriptedLink {
    fn send(&mut self, delivery: Delivery, _message: Vec<u8>) -> Result<(), TransportError> {
        match delivery {
            Delivery::Reliable => Ok(()),
            Delivery::Unreliable => {
                self.frames_tried.fetch_add(1, Ordering::Relaxed);
                Err((self.refusal)())
            }
        }
    }

    fn is_congested(&mut self) -> bool {
        self.congested
    }

    fn capacity(&self) -> Option<u64> {
        None
    }

    fn was_interrupted(&mut self) -> bool {
        false
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        unimplemented!("there is no sound here")
    }

    fn close(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

/// The sending half of a client whose host hears its greeting and nothing
/// after it: the connection fails to take the rest.
struct OnlyGreets {
    greeted: bool,
}

impl MessageSender for OnlyGreets {
    fn send(&mut self, _delivery: Delivery, _message: Vec<u8>) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.greeted, true) {
            return Err(TransportError::Lost("the peer is gone".to_owned()));
        }
        Ok(())
    }

    fn is_congested(&mut self) -> bool {
        false
    }

    fn capacity(&self) -> Option<u64> {
        None
    }

    fn was_interrupted(&mut self) -> bool {
        false
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        unimplemented!("there is no sound here")
    }

    fn close(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

/// A source that asks for a stop while it captures its only frame.
struct StopsWhileCapturing {
    inner: SyntheticCapturer,
    stop: StopSignal,
}

impl Capturer for StopsWhileCapturing {
    fn epoch(&self) -> Instant {
        self.inner.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.stop.request();
        self.inner.next_frame(timeout)
    }
}

/// A renderer that breaks down in the middle of its work.
struct Panics;

impl Renderer for Panics {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        panic!("the renderer broke down");
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }
}

/// A decoder of `codec` that makes the same small picture of every frame,
/// and tells the test about each.
struct Blank {
    codec: Codec,
    decoded: mpsc::Sender<()>,
}

impl Decoder for Blank {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        // Nobody is waiting if the test has already failed.
        let _ = self.decoded.send(());
        let pixels = vec![0; 4];
        let size = cast_frame::Size::new(1, 1);
        let frame = Frame::from_packed(size, cast_frame::PixelFormat::Bgrx8, pixels, frame.pts)?;
        Ok(Some(frame))
    }
}

/// A decoder that is a frame late: of each frame it makes the picture of
/// the one before.
struct Late {
    inner: RawDecoder,
    held: Option<Frame>,
}

impl Decoder for Late {
    fn codec(&self) -> Codec {
        self.inner.codec()
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        let decoded = self.inner.decode(frame)?;
        Ok(std::mem::replace(&mut self.held, decoded))
    }
}

/// A decoder that breaks down in the middle of its work.
struct PanickingDecoder;

impl Decoder for PanickingDecoder {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn decode(&mut self, _frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        panic!("the decoder broke down");
    }
}

/// Runs `pipeline` on another thread and returns what it panicked with, if
/// it did. A pipeline that neither ends nor panics fails the test.
fn panic_of<T: Send + 'static>(pipeline: impl FnOnce() -> T + Send + 'static) -> Option<String> {
    let outcome = in_background(move || {
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(pipeline));
        caught.err().map(|panic| {
            let said = panic.downcast_ref::<&str>().copied().unwrap_or("something");
            said.to_owned()
        })
    });
    outcome.finished()
}

/// A renderer that cannot show anything.
struct Broken;

impl Renderer for Broken {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Err(RenderError::Backend("nothing to draw on".into()))
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }
}

/// Runs a synthetic host against a client that sends `messages` and ends as
/// told.
fn host_outcome(messages: &[Vec<u8>], ending: Ending) -> Result<HostSummary, SessionError> {
    // Nobody reads what the host sends, so it all has to fit.
    let (host, client) = loopback::pair(ROOMY);
    let _client = script(client, messages, ending);
    start_host(synthetic_host(host, Some(FRAME_COUNT))).finished()
}

/// The greeting of a peer that speaks `version` and has the raw codec.
fn hello(version: u16) -> Vec<u8> {
    let codecs = vec![Codec::Raw];
    Message::Hello { version, codecs }.encode()
}

fn greeting() -> Vec<u8> {
    hello(PROTOCOL_VERSION)
}

/// The greeting of a peer that has `codecs`.
fn greeting_with(codecs: &[Codec]) -> Vec<u8> {
    Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: codecs.to_vec(),
    }
    .encode()
}

/// The frames of `messages`, which must all be video.
fn frames(messages: &[Message]) -> Vec<&EncodedFrame> {
    messages
        .iter()
        .map(|message| match message {
            Message::Video(packet) => &packet.frame,
            other => panic!("unexpected `{}` message in the stream", other.kind()),
        })
        .collect()
}

/// An encoder that only puts a name on its frames: they are of `codec`, and
/// a keyframe is one that was asked for.
struct Labels {
    codec: Codec,
    keyframe_asked: bool,
}

impl Labels {
    fn of(codec: Codec) -> Box<dyn Encoder> {
        Box::new(Self {
            codec,
            keyframe_asked: false,
        })
    }
}

impl Encoder for Labels {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn request_keyframe(&mut self) {
        self.keyframe_asked = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        Ok(EncodedFrame {
            codec: self.codec,
            keyframe: std::mem::take(&mut self.keyframe_asked),
            pts: frame.pts(),
            data: Vec::new().into(),
        })
    }

    fn can_refine(&self) -> bool {
        false
    }

    /// Like the raw codec, it keeps to no rate.
    fn target(&self) -> Option<Target> {
        None
    }

    fn retarget(&mut self, _target: Target) {}
}

/// The sequence numbers of `messages`, which must all be video.
fn video_sequences(messages: &[Message]) -> Vec<u64> {
    messages
        .iter()
        .map(|message| match message {
            Message::Video(packet) => packet.sequence,
            other => panic!("unexpected `{}` message in the stream", other.kind()),
        })
        .collect()
}

/// A capturer that tells the test when its source has ended.
struct SignalsEnd {
    inner: SyntheticCapturer,
    ended: mpsc::Sender<()>,
}

impl Capturer for SignalsEnd {
    fn epoch(&self) -> Instant {
        self.inner.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let captured = self.inner.next_frame(timeout)?;
        if matches!(captured, Captured::Ended) {
            // Nobody is waiting if the test has already failed.
            let _ = self.ended.send(());
        }
        Ok(captured)
    }
}

/// A source with nothing to show, like a screen that does not change.
///
/// It gives up after a number of waits no test needs, so a host that never
/// stops asking fails its test instead of running for ever.
struct Still {
    waits_left: u32,
    epoch: Instant,
}

impl Still {
    fn screen() -> Self {
        Self {
            waits_left: 1_000,
            epoch: Instant::now(),
        }
    }
}

impl Capturer for Still {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.waits_left = self
            .waits_left
            .checked_sub(1)
            .expect("the host went on asking a source that has nothing");
        thread::sleep(timeout);
        Ok(Captured::TimedOut)
    }
}

/// A source that gives a few frames and then has nothing more to show, like
/// a screen that changed and now stands still.
struct ThenStill {
    frames: SyntheticCapturer,
    still: Still,
}

impl Capturer for ThenStill {
    fn epoch(&self) -> Instant {
        self.frames.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        match self.frames.next_frame(timeout)? {
            Captured::Ended => self.still.next_frame(timeout),
            captured => Ok(captured),
        }
    }
}

#[test]
fn the_last_frame_before_a_screen_stands_still_goes_once_the_connection_has_room() {
    let (host, mut client) = loopback::pair(CRAMPED);
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(3)),
        still: Still::screen(),
    };
    let encoders: Vec<Box<dyn Encoder>> = vec![Box::new(RawEncoder)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();

    // The client takes nothing while the screen changes: the connection
    // has room for the greeting and two frames, and the third has to wait.
    thread::sleep(Duration::from_millis(100));
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    // The three frames, and the last picture once more once it has stood.
    let messages: Vec<_> = (0..4).filter_map(|_| next_message(&mut client)).collect();
    client.sender.close().unwrap();

    let summary = host.finished().unwrap();
    assert_eq!(video_sequences(&messages), [0, 1, 2, 3]);
    let frames = frames(&messages);
    assert_eq!(frames[3].data, frames[2].data, "another picture was sent");
    assert!(frames[3].pts > frames[2].pts);
    assert_eq!(
        (
            summary.frames_sent,
            summary.frames_repeated,
            summary.frames_skipped
        ),
        (4, 1, 0)
    );
}

/// An encoder of raw pixels that says it could make a frame finer until it
/// has made `finest_after` of them.
struct Refines {
    encoded: u32,
    finest_after: u32,
}

impl Refines {
    fn after(frames: u32) -> Box<dyn Encoder> {
        Box::new(Self {
            encoded: 0,
            finest_after: frames,
        })
    }
}

impl Encoder for Refines {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn request_keyframe(&mut self) {}

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        self.encoded += 1;
        RawEncoder.encode(frame)
    }

    fn can_refine(&self) -> bool {
        self.encoded < self.finest_after
    }

    /// Like the raw codec, it keeps to no rate.
    fn target(&self) -> Option<Target> {
        None
    }

    fn retarget(&mut self, _target: Target) {}
}

/// Longer than a host waits before it sends a picture that stands again.
const QUIET: Duration = Duration::from_millis(300);

/// The video `connection` receives until nothing comes for [`QUIET`].
fn video_until_quiet(connection: &mut Connection) -> Vec<VideoPacket> {
    let deadline = Instant::now() + PATIENCE;
    let mut video = Vec::new();
    loop {
        assert!(Instant::now() < deadline, "the video never stopped");
        match connection.receiver.recv(QUIET).unwrap() {
            Received::Message(bytes, _) => match Message::decode(bytes).unwrap() {
                Message::Video(packet) => video.push(packet),
                other => panic!("the host sent {other:?}"),
            },
            Received::TimedOut | Received::Ended => return video,
        }
    }
}

/// Streams a screen that changes once and then stands still, through
/// `encoder`, to a client that the test plays and that takes nothing for a
/// while. Returns the video it took once it did, and what the host says.
fn still_screen_through(encoder: Box<dyn Encoder>) -> (Vec<VideoPacket>, HostSummary) {
    let (host, mut client) = loopback::pair(CRAMPED);
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(1)),
        still: Still::screen(),
    };
    let host = start_host(HostPipeline::new(Box::new(capturer), vec![encoder], host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();

    // Room for the greeting and two frames: what is sent again after them
    // waits for the client.
    thread::sleep(QUIET);
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let video = video_until_quiet(&mut client);
    client.sender.close().unwrap();
    (video, host.finished().unwrap())
}

#[test]
fn a_still_picture_is_sent_again_while_its_encoder_makes_it_finer_and_once_after() {
    // Finer after the first frame and the first two sent again, as fine as
    // it gets after the third: the fourth is for a decoder a frame late.
    let (video, summary) = still_screen_through(Refines::after(3));

    let sequences: Vec<u64> = video.iter().map(|packet| packet.sequence).collect();
    assert_eq!(sequences, [0, 1, 2, 3]);
    for again in &video[1..] {
        assert_eq!(again.frame.data, video[0].frame.data);
    }
    assert!(video.is_sorted_by(|earlier, later| earlier.frame.pts < later.frame.pts));
    // What waited for room to go again was no frame of the source.
    assert_eq!(
        (
            summary.frames_sent,
            summary.frames_repeated,
            summary.frames_skipped
        ),
        (4, 3, 0)
    );
}

#[test]
fn a_still_picture_that_never_stops_getting_finer_is_sent_again_a_bounded_number_of_times() {
    let (video, summary) = still_screen_through(Refines::after(u32::MAX));

    // The most the host sends a picture again, by its own count.
    assert_eq!(video.len(), 1 + 30);
    assert_eq!(summary.frames_repeated, 30);
}

/// A screen that changes at each of its moments, counted from the start
/// of its stream, stands still in between, and ends at the last one.
struct ChangesAt {
    epoch: Instant,
    changes: VecDeque<Duration>,
    end: Duration,
    shown: u64,
}

impl ChangesAt {
    fn moments(changes: &[Duration], end: Duration) -> Self {
        Self {
            epoch: Instant::now(),
            changes: changes.iter().copied().collect(),
            end,
            shown: 0,
        }
    }
}

impl Capturer for ChangesAt {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let now = self.epoch.elapsed();
        let next = self.changes.front().copied().unwrap_or(self.end);
        if now < next {
            thread::sleep(timeout.min(next.saturating_sub(now)));
            return Ok(Captured::TimedOut);
        }
        if self.changes.pop_front().is_none() {
            return Ok(Captured::Ended);
        }
        let pixels = test_pattern(SIZE, self.shown);
        self.shown += 1;
        let frame = Frame::from_packed(SIZE, PixelFormat::Bgra8, pixels, next)?;
        Ok(Captured::Frame(frame))
    }
}

#[test]
fn a_picture_that_waits_to_go_again_is_no_frame_left_out_when_the_screen_changes() {
    let (host, mut client) = loopback::pair(CRAMPED);
    let changes = [Duration::ZERO, Duration::from_millis(300)];
    let capturer = ChangesAt::moments(&changes, Duration::from_millis(600));
    let encoders = vec![Refines::after(u32::MAX)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();

    // The client takes nothing until the screen has changed again: the
    // picture that waits to go again then gives way to the change.
    thread::sleep(Duration::from_millis(450));
    let messages = messages_until_the_close(&mut client);

    let summary = host.finished().unwrap();
    assert_eq!(summary.frames_skipped, 0);
    let change = RawEncoder
        .encode(
            &Frame::from_packed(
                SIZE,
                PixelFormat::Bgra8,
                test_pattern(SIZE, 1),
                Duration::ZERO,
            )
            .unwrap(),
        )
        .unwrap();
    let frames = frames(&messages[1..]);
    assert!(
        frames.iter().any(|frame| frame.data == change.data),
        "the change never went"
    );
}

#[test]
fn a_decoder_that_is_a_frame_late_shows_the_last_picture_before_a_screen_stands_still() {
    let (host, client) = loopback::pair(ROOMY);
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(3)),
        still: Still::screen(),
    };
    let encoders: Vec<Box<dyn Encoder>> = vec![Box::new(RawEncoder)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = in_background({
        let stop = stop.clone();
        move || {
            let late = Late {
                inner: RawDecoder,
                held: None,
            };
            ClientPipeline::new(client, vec![Box::new(late)], Box::new(renderer)).run(&stop)
        }
    });

    let last = test_pattern(SIZE, 2);
    let shown = eventually(|| {
        let presented = presented.lock().unwrap();
        presented.iter().any(|frame| frame.pixels == last)
    });
    stop.request();

    client.finished().unwrap();
    host.finished().unwrap();
    assert!(shown, "the last picture was never shown");
}

#[test]
fn a_client_that_asks_for_a_keyframe_while_the_screen_stands_still_is_sent_the_picture_as_one() {
    let (host, mut client) = loopback::pair(ROOMY);
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(1)),
        still: Still::screen(),
    };
    let host = start_host(HostPipeline::new(
        Box::new(capturer),
        vec![Labels::of(Codec::Raw)],
        host,
    ));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    // The picture, and once more for a decoder that is a frame late.
    let before: Vec<bool> = video_until_quiet(&mut client)
        .iter()
        .map(|packet| packet.frame.keyframe)
        .collect();

    let request = Message::KeyframeRequest.encode();
    client.sender.send(Delivery::Reliable, request).unwrap();
    // A keyframe made of the picture, and once more after it.
    let after: Vec<bool> = video_until_quiet(&mut client)
        .iter()
        .map(|packet| packet.frame.keyframe)
        .collect();
    client.sender.close().unwrap();

    assert_eq!(before, [true, false]);
    assert_eq!(after, [true, false]);
    host.finished().unwrap();
}

/// A video message whose payload no decoder accepts.
fn undecodable_video() -> Vec<u8> {
    let pts = Duration::ZERO;
    let frame = EncodedFrame {
        codec: Codec::Raw,
        keyframe: true,
        pts,
        data: vec![0xFF].into(),
    };
    Message::Video(VideoPacket {
        sequence: 0,
        independent_from: 0,
        sent: Duration::ZERO,
        frame,
    })
    .encode()
}

#[test]
fn each_side_accepts_what_the_protocol_document_says_it_does() {
    // Spelled out: a number that changes here changes the protocol.
    const KIB: usize = 1024;
    let host = HostPipeline::RECEIVE_LIMITS;
    let client = ClientPipeline::RECEIVE_LIMITS;

    assert_eq!((host.reliable, host.unreliable), (64 * KIB, 0));
    assert_eq!(
        (client.reliable, client.unreliable),
        (96 * KIB, 64 * KIB * KIB)
    );
}

#[test]
fn a_stream_reaches_the_renderer_intact_and_in_order() {
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);

    let host = start_host(synthetic_host(host, Some(FRAME_COUNT)));
    let client_summary = start_client(client, renderer).finished().unwrap();
    let host_summary = host.finished().unwrap();

    assert_eq!(
        (host_summary.frames_sent, host_summary.frames_skipped),
        (FRAME_COUNT, 0)
    );
    // Every frame arrived, and was either shown or replaced by a newer one
    // before the renderer was free.
    assert_eq!(client_summary.frames_lost, 0);
    assert_eq!(
        client_summary.frames_presented + client_summary.frames_skipped,
        FRAME_COUNT
    );
    let presented = presented.lock().unwrap();
    assert_eq!(
        u64::try_from(presented.len()).unwrap(),
        client_summary.frames_presented
    );
    assert_shows_the_stream(&presented, FRAME_COUNT);
}

#[test]
fn every_frame_is_presented_when_the_renderer_keeps_up() {
    let mut watched = Watched::greeted();

    for (index, shown) in [(0, 1), (1, 2), (2, 3)] {
        watched.send(index, shown);
    }

    let (summary, presented) = watched.closed();
    assert_eq!(
        (
            summary.frames_presented,
            summary.frames_skipped,
            summary.frames_lost
        ),
        (3, 0, 0)
    );
    assert_presented(&presented.lock().unwrap(), &[0, 1, 2]);
}

#[test]
fn a_renderer_that_falls_behind_is_handed_the_newest_frame() {
    const SENT: u64 = 4;
    let (mut host, client) = loopback::pair(ROOMY);
    let (let_go, go_on) = mpsc::channel();
    let (report, frames_decoded) = mpsc::channel();
    let recording = RecordingRenderer::default();
    let presented = Arc::clone(&recording.presented);
    let client = in_background(move || {
        let decoder = ReportsFrames {
            inner: RawDecoder,
            decoded: report,
        };
        let renderer = Slow { recording, go_on };
        ClientPipeline::new(client, vec![Box::new(decoder)], Box::new(renderer))
            .run(&StopSignal::new())
    });

    // The renderer is still busy with the first frame when the others
    // arrive, one after another.
    host.sender.send(Delivery::Reliable, greeting()).unwrap();
    for index in 0..SENT {
        host.sender
            .send(Delivery::Reliable, video_message(index))
            .unwrap();
        frames_decoded.recv_timeout(PATIENCE).unwrap();
    }
    host.sender.close().unwrap();
    drop(let_go);

    let summary = client.finished().unwrap();
    let presented = presented.lock().unwrap();
    // The second frame was replaced by the third before anybody took it.
    // Whether the third was replaced too is a matter of timing; that the
    // last one is shown is not.
    assert!(summary.frames_skipped >= 1, "no frame was skipped");
    assert_eq!(summary.frames_presented + summary.frames_skipped, SENT);
    assert_eq!(summary.frames_lost, 0);
    assert_shows_the_stream(&presented, SENT);
}

#[test]
fn the_renderer_is_attended_while_no_frame_arrives() {
    let (mut host, client) = loopback::pair(ROOMY);
    let renderer = Closable::default();
    let attended = Arc::clone(&renderer.attended);
    let client = start_client(client, renderer);

    host.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Nothing to present, for as long as it takes: a window is attended
    // many times a second whether frames arrive or not.
    assert!(
        eventually(|| attended.load(Ordering::Relaxed) >= 10),
        "the renderer was attended {} times",
        attended.load(Ordering::Relaxed)
    );
    host.sender.close().unwrap();

    client.finished().unwrap();
}

#[test]
fn a_closed_window_ends_the_stream_with_an_orderly_close() {
    let (mut host, client) = loopback::pair(ROOMY);
    let renderer = Closable::default();
    let presented = Arc::clone(&renderer.recording.presented);
    let closed = Arc::clone(&renderer.closed);
    let client = start_client(client, renderer);

    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }
    assert!(
        eventually(|| presented.lock().unwrap().len() == 1),
        "the client never presented the frame"
    );
    // The host goes on, and would for ever: it is the user who leaves.
    closed.store(true, Ordering::Relaxed);

    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_presented, 1);
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_renderer_that_fails_ends_the_session() {
    let (mut host, client) = loopback::pair(ROOMY);
    let client = start_client(client, Broken);

    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }

    let error = client.finished().unwrap_err();
    assert!(
        matches!(error, SessionError::Render(_)),
        "the session ended with {error:?}"
    );
    // The half that talks to the host was told to leave, and did so in
    // order.
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn host_greets_then_sends_frames_numbered_from_zero_and_closes() {
    let (host, mut client) = loopback::pair(ROOMY);
    let host = start_host(synthetic_host(host, Some(FRAME_COUNT)));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    let messages = messages_until_the_close(&mut client);
    host.finished().unwrap();

    assert_eq!(
        messages[0],
        Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: vec![Codec::Raw],
        }
    );
    assert_eq!(
        video_sequences(&messages[1..]),
        (0..FRAME_COUNT).collect::<Vec<_>>()
    );
}

#[test]
fn host_serves_a_client_that_greets() {
    let summary = host_outcome(&[greeting()], Ending::Stays).unwrap();

    assert_eq!(summary.frames_sent, FRAME_COUNT);
}

#[test]
fn host_ends_the_session_of_a_client_that_speaks_after_its_greeting() {
    // A client may ask for a keyframe and for what the clock reads, and say
    // how many frames it decodes, and none of that is among these.
    let pong = Message::Pong {
        asked: Duration::ZERO,
        heard: Duration::ZERO,
        answered: Duration::ZERO,
    };
    for (unexpected, kind) in [
        (greeting(), "hello"),
        (video_message(0), "video"),
        (pong.encode(), "pong"),
    ] {
        let error = host_outcome(&[greeting(), unexpected], Ending::Stays).unwrap_err();

        assert!(
            matches!(error, SessionError::UnexpectedMessage(said) if said == kind),
            "a second `{kind}` ended the session with {error:?}"
        );
    }
}

#[test]
fn host_ends_its_stream_without_an_error_when_the_client_leaves() {
    let (host, mut client) = loopback::pair(CRAMPED);
    // A source without an end: only the client leaving ends this stream.
    let host = start_host(synthetic_host(host, None));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut client), Some(Message::Video(_))));
    client.sender.close().unwrap();

    let summary = host.finished().unwrap();
    assert!(summary.frames_sent >= 1);
}

#[test]
fn host_learns_how_its_client_went_when_sending_to_it_fails() {
    for leaves_in_order in [true, false] {
        let (host, mut client) = loopback::pair(ROOMY);
        let host = start_host(synthetic_host(host, None));

        client.sender.send(Delivery::Reliable, greeting()).unwrap();
        assert!(matches!(
            next_message(&mut client),
            Some(Message::Hello { .. })
        ));
        // From here on nobody takes what the host sends: a frame fails to
        // leave while the client has not said a word about leaving.
        let Connection {
            mut sender,
            receiver,
            ..
        } = client;
        drop(receiver);
        // Time for the host to fail, well within the time it then waits to
        // learn why.
        thread::sleep(Duration::from_millis(100));
        if leaves_in_order {
            sender.close().unwrap();
        }
        drop(sender);

        let outcome = host.finished();
        if leaves_in_order {
            assert!(outcome.is_ok(), "a client that left gave {outcome:?}");
        } else {
            assert!(
                matches!(outcome, Err(SessionError::Transport(_))),
                "a client that was lost gave {outcome:?}"
            );
        }
    }
}

#[test]
fn client_learns_how_its_host_went_when_speaking_to_it_fails() {
    for ending in [Ending::Closes, Ending::Vanishes, Ending::Stays] {
        let messages = [greeting(), video_message(0)];
        let (host, client) = loopback::pair(capacity_for(&messages));
        let _host = script(host, &messages, ending);
        let client = Connection {
            sender: Box::new(OnlyGreets { greeted: false }),
            receiver: client.receiver,
            route: client.route,
        };
        let renderer = RecordingRenderer::default();
        let presented = Arc::clone(&renderer.presented);

        let outcome = start_client(client, renderer).finished();

        match ending {
            Ending::Closes => {
                assert!(outcome.is_ok(), "a host that closed gave {outcome:?}");
                assert_presented(&presented.lock().unwrap(), &[0]);
            }
            Ending::Vanishes | Ending::Stays => assert!(
                matches!(outcome, Err(SessionError::Transport(_))),
                "a host that ended as {ending:?} gave {outcome:?}"
            ),
        }
    }
}

#[test]
fn host_rejects_a_client_with_another_protocol_version() {
    let theirs = PROTOCOL_VERSION + 1;

    let error = host_outcome(&[hello(theirs)], Ending::Closes).unwrap_err();

    assert!(matches!(
        error,
        SessionError::IncompatibleVersion { ours: PROTOCOL_VERSION, theirs: version } if version == theirs
    ));
}

#[test]
fn a_host_streams_in_the_codec_it_wants_most_among_those_its_client_shows() {
    let (host, mut client) = loopback::pair(ROOMY);
    let encoders = vec![
        Labels::of(Codec::Hevc),
        Labels::of(Codec::H264),
        Box::new(RawEncoder),
    ];
    let capturer = synthetic_capturer(Some(FRAME_COUNT));
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));

    let shown = greeting_with(&[Codec::Raw, Codec::H264]);
    client.sender.send(Delivery::Reliable, shown).unwrap();
    let messages = messages_until_the_close(&mut client);
    host.finished().unwrap();

    let offered = vec![Codec::Hevc, Codec::H264, Codec::Raw];
    assert!(
        matches!(&messages[0], Message::Hello { codecs, .. } if codecs == &offered),
        "the host greeted with {:?}",
        messages[0]
    );
    let codecs: Vec<Codec> = frames(&messages[1..])
        .iter()
        .map(|frame| frame.codec)
        .collect();
    assert_eq!(u64::try_from(codecs.len()).unwrap(), FRAME_COUNT);
    assert!(
        codecs.iter().all(|&codec| codec == Codec::H264),
        "the stream had frames of {codecs:?}"
    );
}

#[test]
fn the_first_frame_of_a_stream_is_a_keyframe_and_the_next_ones_are_not() {
    let (host, mut client) = loopback::pair(ROOMY);
    let capturer = synthetic_capturer(Some(FRAME_COUNT));
    let encoders = vec![Labels::of(Codec::Raw)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    let messages = messages_until_the_close(&mut client);
    host.finished().unwrap();

    let keyframes: Vec<bool> = frames(&messages[1..])
        .iter()
        .map(|frame| frame.keyframe)
        .collect();
    assert_eq!(keyframes, [true, false, false, false, false]);
}

#[test]
fn a_host_does_not_stream_to_a_client_that_shows_none_of_its_codecs() {
    let error = host_outcome(&[greeting_with(&[Codec::Hevc])], Ending::Closes).unwrap_err();

    assert!(
        matches!(
            &error,
            SessionError::NoCommonCodec { host, client }
                if host == &[Codec::Raw] && client == &[Codec::Hevc]
        ),
        "the host ended with {error:?}"
    );
    assert!(error.is_the_peers_doing());
}

/// The frame a host sends next to the client played by the test.
fn next_frame(client: &mut Connection) -> EncodedFrame {
    match next_message(client) {
        Some(Message::Video(packet)) => packet.frame,
        other => panic!("the host sent {other:?} in place of a frame"),
    }
}

#[test]
fn a_host_sends_a_keyframe_to_a_client_that_asks_for_one_and_no_other() {
    /// More frames than the host sends before the keyframe is due.
    const MANY: usize = 10_000;
    let (host, mut client) = loopback::pair(ROOMY);
    let capturer = Box::new(synthetic_capturer(None));
    let host = start_host(HostPipeline::new(
        capturer,
        vec![Labels::of(Codec::Raw)],
        host,
    ));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let before: Vec<bool> = (0..3).map(|_| next_frame(&mut client).keyframe).collect();
    let request = Message::KeyframeRequest.encode();
    client.sender.send(Delivery::Reliable, request).unwrap();
    // The host makes it wait until the first keyframe is old enough.
    let waited = (0..MANY)
        .take_while(|_| !next_frame(&mut client).keyframe)
        .count();
    let after: Vec<bool> = (0..3).map(|_| next_frame(&mut client).keyframe).collect();
    drop(client);

    assert_eq!(before, [true, false, false]);
    assert!(waited < MANY, "no keyframe followed the request");
    assert_eq!(after, [false, false, false]);
    // The host learns that its client is gone, one way or the other.
    let _ = host.finished();
}

/// The sending half of a connection that has to go on by another path when
/// the test says so.
struct Interrupted {
    inner: Box<dyn MessageSender>,
    now: Arc<AtomicBool>,
}

impl MessageSender for Interrupted {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        self.inner.send(delivery, message)
    }

    fn is_congested(&mut self) -> bool {
        self.inner.is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        self.inner.capacity()
    }

    fn was_interrupted(&mut self) -> bool {
        self.now.swap(false, Ordering::Relaxed)
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        self.inner.prompt()
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close()
    }
}

#[test]
fn a_host_whose_connection_was_interrupted_sends_a_keyframe_without_being_asked() {
    let (mut host, mut client) = loopback::pair(ROOMY);
    let interrupted = Arc::new(AtomicBool::new(false));
    host.sender = Box::new(Interrupted {
        inner: host.sender,
        now: Arc::clone(&interrupted),
    });
    // The screen stands still, so that nothing else would make a frame.
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(1)),
        still: Still::screen(),
    };
    let encoders = vec![Labels::of(Codec::Raw)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let mut keyframes = || -> Vec<bool> {
        let packets = video_until_quiet(&mut client);
        packets.iter().map(|packet| packet.frame.keyframe).collect()
    };
    let before = keyframes();

    interrupted.store(true, Ordering::Relaxed);
    let after = keyframes();
    client.sender.close().unwrap();

    assert_eq!(before, [true, false]);
    // The picture as a keyframe, and once more for a decoder that is late.
    assert_eq!(after, [true, false]);
    host.finished().unwrap();
}

/// An encoder that puts a name on its frames, as [`Labels`] does, and
/// leaves frames out of what later ones refer to when it is asked, where it
/// can: it says which frames it was asked to.
struct Forgets {
    labels: Labels,
    can: bool,
    asked: Arc<Mutex<Vec<Duration>>>,
}

impl Forgets {
    fn asked_to(can: bool) -> (Box<dyn Encoder>, Arc<Mutex<Vec<Duration>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let encoder = Self {
            labels: Labels {
                codec: Codec::Raw,
                keyframe_asked: false,
            },
            can,
            asked: Arc::clone(&asked),
        };
        (Box::new(encoder), asked)
    }
}

impl Encoder for Forgets {
    fn codec(&self) -> Codec {
        self.labels.codec()
    }

    fn request_keyframe(&mut self) {
        self.labels.request_keyframe();
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        self.labels.encode(frame)
    }

    fn can_refine(&self) -> bool {
        false
    }

    fn target(&self) -> Option<Target> {
        None
    }

    fn retarget(&mut self, _target: Target) {}

    fn forget(&mut self, lost: Duration) -> bool {
        self.asked.lock().unwrap().push(lost);
        self.can
    }
}

/// The next video message, of a host that sends nothing else.
fn next_packet(client: &mut Connection) -> VideoPacket {
    match next_message(client) {
        Some(Message::Video(packet)) => packet,
        other => panic!("the host sent {other:?} in place of a frame"),
    }
}

#[test]
fn a_host_sends_a_client_that_lacks_frames_one_that_depends_on_none_of_them() {
    let (host, mut client) = loopback::pair(ROOMY);
    let (encoder, asked) = Forgets::asked_to(true);
    let capturer = Box::new(synthetic_capturer(None));
    let host = start_host(HostPipeline::new(capturer, vec![encoder], host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let before: Vec<VideoPacket> = (0..4).map(|_| next_packet(&mut client)).collect();

    // Frame 2 never reached the client.
    let missing = Message::Missing { since: 2 }.encode();
    client.sender.send(Delivery::Reliable, missing).unwrap();
    let answer = (0..10_000)
        .map(|_| next_packet(&mut client))
        .find(|packet| packet.independent_from < packet.sequence)
        .expect("no frame answered the report");
    let after: Vec<VideoPacket> = (0..3).map(|_| next_packet(&mut client)).collect();
    client.sender.close().unwrap();

    // The encoder was asked to leave out the frame the client lacks, known
    // by the time it was shown at, and the next frame says it depends on
    // none from it on. No keyframe was needed.
    assert_eq!(*asked.lock().unwrap(), [before[2].frame.pts]);
    assert_eq!(answer.independent_from, 2);
    assert!(!answer.frame.keyframe);
    // Every other frame may depend on every one before it.
    assert_eq!(before[0].independent_from, 0);
    for packet in before[1..].iter().chain(&after) {
        assert_eq!(packet.independent_from, packet.sequence);
        assert!(!packet.frame.keyframe);
    }
    let summary = host.finished().unwrap();
    assert_eq!(summary.frames_recovering, 1);
}

#[test]
fn a_host_whose_encoder_cannot_leave_frames_out_sends_a_keyframe_in_their_place() {
    let (host, mut client) = loopback::pair(ROOMY);
    let (encoder, asked) = Forgets::asked_to(false);
    let capturer = Box::new(synthetic_capturer(None));
    let host = start_host(HostPipeline::new(capturer, vec![encoder], host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let before: Vec<VideoPacket> = (0..4).map(|_| next_packet(&mut client)).collect();

    let missing = Message::Missing { since: 2 }.encode();
    client.sender.send(Delivery::Reliable, missing).unwrap();
    // The keyframe waits until the first one is old enough.
    let answer = (0..10_000)
        .map(|_| next_packet(&mut client))
        .find(|packet| packet.independent_from < packet.sequence)
        .expect("no frame answered the report");
    client.sender.close().unwrap();

    assert_eq!(*asked.lock().unwrap(), [before[2].frame.pts]);
    assert!(answer.frame.keyframe);
    assert_eq!(answer.independent_from, 0);
    let summary = host.finished().unwrap();
    assert_eq!(summary.frames_recovering, 0);
}

#[test]
fn a_report_of_frames_never_sent_costs_a_keyframe_at_most_and_asks_nothing_of_the_encoder() {
    let (host, mut client) = loopback::pair(ROOMY);
    let (encoder, asked) = Forgets::asked_to(true);
    let capturer = Box::new(synthetic_capturer(None));
    let host = start_host(HostPipeline::new(capturer, vec![encoder], host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    next_packet(&mut client);

    let missing = Message::Missing { since: u64::MAX }.encode();
    client.sender.send(Delivery::Reliable, missing).unwrap();
    let answer = (0..10_000)
        .map(|_| next_packet(&mut client))
        .find(|packet| packet.independent_from < packet.sequence)
        .expect("no frame answered the report");
    drop(client);

    assert!(answer.frame.keyframe);
    assert_eq!(*asked.lock().unwrap(), Vec::<Duration>::new());
    let _ = host.finished();
}

#[test]
fn a_client_that_lacks_frames_while_the_screen_stands_still_is_sent_the_picture_again() {
    let (host, mut client) = loopback::pair(ROOMY);
    let capturer = ThenStill {
        frames: synthetic_capturer(Some(3)),
        still: Still::screen(),
    };
    let (encoder, asked) = Forgets::asked_to(true);
    let host = start_host(HostPipeline::new(Box::new(capturer), vec![encoder], host));
    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    // The three pictures, and the last once more.
    let before = video_until_quiet(&mut client);

    let missing = Message::Missing { since: 1 }.encode();
    client.sender.send(Delivery::Reliable, missing).unwrap();
    let after = video_until_quiet(&mut client);
    client.sender.close().unwrap();

    assert_eq!(before.len(), 4);
    assert_eq!(*asked.lock().unwrap(), [before[1].frame.pts]);
    // The picture again, independent of frame 1 on, and once more after
    // it, for a decoder that is a frame late.
    let independence: Vec<u64> = after.iter().map(|packet| packet.independent_from).collect();
    assert_eq!(independence, [1, 5]);
    host.finished().unwrap();
}

#[test]
fn host_does_not_stream_to_a_client_that_never_greets() {
    let error = host_outcome(&[], Ending::Closes).unwrap_err();

    assert!(matches!(error, SessionError::ClosedBeforeHandshake));
}

#[test]
fn host_skips_frames_while_the_client_falls_behind() {
    const CAPTURED: u64 = 50;
    let (host, mut client) = loopback::pair(CRAMPED);
    let (ended, source_ended) = mpsc::channel();
    let capturer = SignalsEnd {
        inner: synthetic_capturer(Some(CAPTURED)),
        ended,
    };
    let pipeline = HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], host);

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    let host = start_host(pipeline);
    // The client takes nothing until the host has gone through every frame.
    // A host that waits for room instead of skipping never gets there.
    source_ended
        .recv_timeout(Duration::from_secs(10))
        .expect("the host is stuck behind a client that reads nothing");
    let messages = messages_until_the_close(&mut client);
    let summary = host.finished().unwrap();

    // Two frames fit behind the greeting; the host never waited to send more.
    assert_eq!(
        (summary.frames_sent, summary.frames_skipped),
        (2, CAPTURED - 2)
    );
    // The frames that were sent are numbered without gaps, so the client
    // does not mistake the skipped ones for lost ones.
    assert_eq!(video_sequences(&messages[1..]), [0, 1]);
}

#[test]
fn host_stops_when_the_client_disconnects_mid_stream() {
    let (host, mut client) = loopback::pair(CRAMPED);
    let host = start_host(synthetic_host(host, None));

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut client), Some(Message::Video(_))));
    drop(client);

    assert!(matches!(host.finished(), Err(SessionError::Transport(_))));
}

#[test]
fn client_accepts_a_stream_without_frames() {
    let summary = client_outcome(&[greeting()]).unwrap();

    assert_eq!((summary.frames_presented, summary.frames_lost), (0, 0));
}

#[test]
fn client_rejects_a_host_with_another_protocol_version() {
    let theirs = PROTOCOL_VERSION + 1;

    let error = client_outcome(&[hello(theirs)]).unwrap_err();

    assert!(matches!(
        error,
        SessionError::IncompatibleVersion { ours: PROTOCOL_VERSION, theirs: version } if version == theirs
    ));
}

#[test]
fn a_client_tells_its_host_the_codec_it_shows() {
    let (mut host, client) = loopback::pair(ROOMY);
    let client = start_client(client, RecordingRenderer::default());

    let greeting = next_message(&mut host);
    host.sender
        .send(Delivery::Reliable, self::greeting())
        .unwrap();
    host.sender.close().unwrap();
    client.finished().unwrap();

    assert!(
        matches!(&greeting, Some(Message::Hello { codecs, .. }) if codecs == &[Codec::Raw]),
        "the client greeted with {greeting:?}"
    );
}

#[test]
fn a_client_does_not_take_a_stream_in_a_codec_it_does_not_show() {
    let error = client_outcome(&[greeting_with(&[Codec::Hevc, Codec::H264])]).unwrap_err();

    assert!(
        matches!(
            &error,
            SessionError::NoCommonCodec { host, client }
                if host == &[Codec::Hevc, Codec::H264] && client == &[Codec::Raw]
        ),
        "the client ended with {error:?}"
    );
}

#[test]
fn a_client_refuses_a_frame_of_a_codec_other_than_the_one_of_its_stream() {
    let frame = EncodedFrame {
        codec: Codec::H264,
        keyframe: true,
        pts: Duration::ZERO,
        data: Vec::new().into(),
    };
    let video = Message::Video(VideoPacket {
        sequence: 0,
        independent_from: 0,
        sent: Duration::ZERO,
        frame,
    })
    .encode();

    let error = client_outcome(&[greeting(), video]).unwrap_err();

    assert!(
        matches!(
            error,
            SessionError::AnotherCodec {
                agreed: Codec::Raw,
                sent: Codec::H264
            }
        ),
        "the client ended with {error:?}"
    );
}

/// A video message with the pixels of the synthetic frame `sequence`,
/// marked as a keyframe or not.
fn video(sequence: u64, keyframe: bool) -> Vec<u8> {
    let Ok(Message::Video(mut packet)) = Message::decode(video_message(sequence)) else {
        panic!("a video message did not decode as one");
    };
    packet.frame.keyframe = keyframe;
    packet.independent_from = if keyframe { 0 } else { sequence };
    Message::Video(packet).encode()
}

/// A video message numbered `sequence` that depends on no frame from
/// `independent_from` on.
fn independent_video(sequence: u64, independent_from: u64) -> Vec<u8> {
    let Ok(Message::Video(mut packet)) = Message::decode(video(sequence, false)) else {
        panic!("a video message did not decode as one");
    };
    packet.independent_from = independent_from;
    Message::Video(packet).encode()
}

/// A video message numbered `sequence` that no decoder accepts, and that is
/// no keyframe.
fn undecodable_delta(sequence: u64) -> Vec<u8> {
    let Ok(Message::Video(mut packet)) = Message::decode(undecodable_video()) else {
        panic!("a video message did not decode as one");
    };
    packet.sequence = sequence;
    packet.independent_from = sequence;
    packet.frame.keyframe = false;
    Message::Video(packet).encode()
}

/// Runs a client against a host that sends `messages` and closes. Returns
/// how the client ended, how many frames it decoded, and what it said to
/// its host after its greeting, its pings aside.
fn client_with_a_say(messages: &[Vec<u8>]) -> (ClientSummary, usize, Vec<Message>) {
    let (mut host, client) = loopback::pair(capacity_for(messages));
    let (report, frames_decoded) = mpsc::channel();
    for message in messages {
        host.sender
            .send(Delivery::Reliable, message.clone())
            .unwrap();
    }
    host.sender.close().unwrap();

    let client = in_background(move || {
        let decoder = ReportsFrames {
            inner: RawDecoder,
            decoded: report,
        };
        ClientPipeline::new(client, vec![Box::new(decoder)], Box::new(NullRenderer))
            .run(&StopSignal::new())
    });
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    let summary = client.finished().unwrap();
    (
        summary,
        frames_decoded.try_iter().count(),
        said_by(&mut host),
    )
}

/// Runs a client against a host that sends `before`, waits for the client
/// to ask for a keyframe, and then sends `after` and closes. Returns how
/// the client ended, how many frames it decoded, and what else it said to
/// its host after its greeting, its pings aside.
///
/// A host that has closed the connection sends no keyframe, and its client
/// asks it for none.
fn client_that_asks_for_a_keyframe(
    before: &[Vec<u8>],
    after: &[Vec<u8>],
) -> (ClientSummary, usize, Vec<Message>) {
    client_that_asks_for(before, &Message::KeyframeRequest, after)
}

/// Runs a client against a host that sends `before`, waits for the client
/// to ask for `asked`, sends `after` and closes. Returns how the client
/// ended, how many frames it decoded, and what it said that the host has
/// not heard.
fn client_that_asks_for(
    before: &[Vec<u8>],
    asked: &Message,
    after: &[Vec<u8>],
) -> (ClientSummary, usize, Vec<Message>) {
    let (mut host, client) = loopback::pair(capacity_for(before).saturating_add(after.len()));
    let (report, frames_decoded) = mpsc::channel();
    for message in before {
        host.sender
            .send(Delivery::Reliable, message.clone())
            .unwrap();
    }

    let client = in_background(move || {
        let decoder = ReportsFrames {
            inner: RawDecoder,
            decoded: report,
        };
        ClientPipeline::new(client, vec![Box::new(decoder)], Box::new(NullRenderer))
            .run(&StopSignal::new())
    });
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host).as_ref(), Some(asked));
    for message in after {
        host.sender
            .send(Delivery::Reliable, message.clone())
            .unwrap();
    }
    host.sender.close().unwrap();
    let summary = client.finished().unwrap();
    (
        summary,
        frames_decoded.try_iter().count(),
        said_by(&mut host),
    )
}

/// What the peer of `connection` has said on it and nobody has heard yet,
/// its pings aside: a client asks what the clock reads whatever becomes of
/// the stream.
fn said_by(connection: &mut Connection) -> Vec<Message> {
    let mut said = Vec::new();
    while let Ok(Received::Message(bytes, _)) = connection.receiver.recv(Duration::ZERO) {
        said.push(Message::decode(bytes).unwrap());
    }
    said.retain(|message| !matches!(message, Message::Ping { .. }));
    said
}

#[test]
fn a_client_that_misses_a_frame_says_so_and_decodes_nothing_until_a_keyframe_comes() {
    const KEY: bool = true;
    const DELTA: bool = false;
    // Frame 1 never arrives.
    let before = [greeting(), video(0, KEY), video(2, DELTA), video(3, DELTA)];
    let after = [video(4, KEY), video(5, DELTA)];

    let (summary, decoded, said) =
        client_that_asks_for(&before, &Message::Missing { since: 1 }, &after);

    // Frames 0, 4 and 5.
    assert_eq!(decoded, 3);
    // The one that never came, and the two that were of no use without it.
    assert_eq!(summary.frames_lost, 3);
    // Asked once: the second frame it could not use came while the host
    // may still have been about to answer.
    assert_eq!(said, []);
}

#[test]
fn a_client_that_misses_frames_goes_on_from_one_that_depends_on_none_of_them() {
    const DELTA: bool = false;
    // Frames 2 and 3 never arrive.
    let before = [greeting(), video(0, true), video(1, DELTA), video(4, DELTA)];
    // Frame 5 depends on frame 3, which never came; frame 6 on none of the
    // missing ones, and frame 7 on frame 6.
    let after = [
        independent_video(5, 3),
        independent_video(6, 2),
        video(7, DELTA),
    ];

    let (summary, decoded, said) =
        client_that_asks_for(&before, &Message::Missing { since: 2 }, &after);

    // Frames 0, 1, 6 and 7, without a keyframe.
    assert_eq!(decoded, 4);
    // The two that never came, and the two that were of no use without
    // them.
    assert_eq!(summary.frames_lost, 4);
    assert_eq!(said, []);
}

#[test]
fn a_frame_that_cannot_be_decoded_asks_for_a_keyframe_instead_of_ending_the_session() {
    let before = [
        greeting(),
        video(0, true),
        undecodable_delta(1),
        video(2, false),
    ];

    let (summary, decoded, said) = client_that_asks_for_a_keyframe(&before, &[video(3, true)]);

    // Frames 0 and 3. The decoder was given frame 1 and failed on it.
    assert_eq!(decoded, 2);
    assert_eq!(summary.frames_lost, 2);
    assert_eq!(said, []);
}

#[test]
fn a_client_asks_a_host_that_has_closed_for_no_keyframe() {
    // Frame 1 never arrives, and the host has closed before the client gets
    // to frame 2: no keyframe will come.
    let stream = [greeting(), video(0, true), video(2, false)];

    let (summary, decoded, said) = client_with_a_say(&stream);

    assert_eq!((decoded, summary.frames_lost), (1, 2));
    assert_eq!(said, []);
}

#[test]
fn a_client_that_misses_nothing_asks_for_nothing() {
    let stream = [greeting(), video(0, true), video(1, false), video(2, false)];

    let (summary, decoded, said) = client_with_a_say(&stream);

    assert_eq!((decoded, summary.frames_lost), (3, 0));
    assert_eq!(said, []);
}

#[test]
fn a_decoder_that_is_a_frame_late_is_no_reason_to_ask_for_a_keyframe() {
    let (mut host, client) = loopback::pair(ROOMY);
    for message in [greeting(), video(0, true), video(1, false), video(2, false)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }
    host.sender.close().unwrap();

    let client = in_background(move || {
        let late = Late {
            inner: RawDecoder,
            held: None,
        };
        ClientPipeline::new(client, vec![Box::new(late)], Box::new(NullRenderer))
            .run(&StopSignal::new())
    });
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    let summary = client.finished().unwrap();

    // The pictures of the first two frames. That of the last one is still
    // with the decoder.
    assert_eq!(summary.frames_presented + summary.frames_skipped, 2);
    assert_eq!(summary.frames_lost, 0);
    // Whatever became of the connection, the client asked for nothing on
    // it.
    assert_eq!(said_by(&mut host), []);
}

#[test]
fn a_client_decodes_with_the_decoder_of_the_codec_its_host_wants_most() {
    let (mut host, client) = loopback::pair(ROOMY);
    let (report, frames_decoded) = mpsc::channel();
    let frame = EncodedFrame {
        codec: Codec::H264,
        keyframe: true,
        pts: Duration::ZERO,
        data: Vec::new().into(),
    };
    let stream = [
        greeting_with(&[Codec::Hevc, Codec::H264, Codec::Raw]),
        Message::Video(VideoPacket {
            sequence: 0,
            independent_from: 0,
            sent: Duration::ZERO,
            frame,
        })
        .encode(),
    ];
    for message in stream {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }
    host.sender.close().unwrap();

    let client = in_background(move || {
        // The raw decoder would refuse the frame; the one of H.264 does
        // not look at it.
        let decoders: Vec<Box<dyn Decoder>> = vec![
            Box::new(RawDecoder),
            Box::new(Blank {
                codec: Codec::H264,
                decoded: report,
            }),
        ];
        ClientPipeline::new(client, decoders, Box::new(NullRenderer)).run(&StopSignal::new())
    });
    let greeting = next_message(&mut host);
    client.finished().unwrap();

    assert!(
        matches!(&greeting, Some(Message::Hello { codecs, .. }) if codecs == &[Codec::Raw, Codec::H264]),
        "the client greeted with {greeting:?}"
    );
    assert_eq!(frames_decoded.try_iter().count(), 1);
}

#[test]
fn client_rejects_a_host_that_hangs_up_without_a_greeting() {
    let error = client_outcome(&[]).unwrap_err();

    assert!(matches!(error, SessionError::ClosedBeforeHandshake));
}

#[test]
fn client_discards_video_that_overtakes_the_greeting() {
    // Were the early frame not discarded, decoding it would fail the session.
    let summary = client_outcome(&[undecodable_video(), greeting()]).unwrap();

    assert_eq!(summary.frames_presented, 0);
}

#[test]
fn client_rejects_a_second_greeting() {
    let error = client_outcome(&[greeting(), greeting()]).unwrap_err();

    assert!(matches!(error, SessionError::UnexpectedMessage("hello")));
}

#[test]
fn client_rejects_a_host_that_says_how_many_frames_it_decodes() {
    let said = Message::DecodeRate { most: None }.encode();

    let error = client_outcome(&[greeting(), said]).unwrap_err();

    assert!(matches!(
        error,
        SessionError::UnexpectedMessage("decode rate")
    ));
}

#[test]
fn client_rejects_bytes_that_are_not_a_message() {
    let error = client_outcome(&[b"GET / HTTP/1.1".to_vec()]).unwrap_err();

    assert!(matches!(error, SessionError::Protocol(_)));
}

#[test]
fn client_stops_on_a_keyframe_it_cannot_decode() {
    // A keyframe depends on nothing: asking for another would not help.
    let error = client_outcome(&[greeting(), undecodable_video()]).unwrap_err();

    assert!(matches!(error, SessionError::Codec(_)));
}

#[test]
fn a_renderer_that_panics_takes_the_pipeline_down_instead_of_leaving_it_running() {
    let (mut host, client) = loopback::pair(ROOMY);
    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }

    // The host goes on for ever: only the panic can end this pipeline.
    let panic = panic_of(move || {
        ClientPipeline::new(client, vec![Box::new(RawDecoder)], Box::new(Panics))
            .run(&StopSignal::new())
    });

    assert_eq!(panic.as_deref(), Some("the renderer broke down"));
    // The half that talks to the host was told to leave, and did so in
    // order.
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_decoder_that_panics_takes_the_pipeline_down_instead_of_leaving_it_running() {
    let (mut host, client) = loopback::pair(ROOMY);
    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }

    let panic = panic_of(move || {
        let decoders: Vec<Box<dyn Decoder>> = vec![Box::new(PanickingDecoder)];
        ClientPipeline::new(client, decoders, Box::new(NullRenderer)).run(&StopSignal::new())
    });

    assert_eq!(panic.as_deref(), Some("the decoder broke down"));
}

#[test]
fn client_counts_the_frames_that_never_arrive() {
    let mut watched = Watched::greeted();

    for (index, shown) in [(0, 1), (3, 2), (4, 3)] {
        watched.send(index, shown);
    }

    let (summary, presented) = watched.closed();
    assert_eq!((summary.frames_presented, summary.frames_lost), (3, 2));
    assert_presented(&presented.lock().unwrap(), &[0, 3, 4]);
}

#[test]
fn client_never_presents_a_frame_older_than_the_last_one() {
    let mut watched = Watched::greeted();

    // The frame that arrives late adds nothing to what was presented.
    for (index, shown) in [(0, 1), (2, 2), (1, 2), (3, 3)] {
        watched.send(index, shown);
    }

    let (summary, presented) = watched.closed();
    assert_eq!((summary.frames_presented, summary.frames_lost), (3, 1));
    assert_presented(&presented.lock().unwrap(), &[0, 2, 3]);
}

#[test]
fn client_reports_a_host_that_vanishes_as_a_lost_connection() {
    let messages = [greeting(), video_message(0)];

    let error = client_outcome_with(&messages, Ending::Vanishes).unwrap_err();

    assert!(matches!(
        error,
        SessionError::Transport(TransportError::Lost(_))
    ));
}

#[test]
fn a_stopped_host_ends_its_stream_with_an_orderly_close() {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    let host = in_background({
        let stop = stop.clone();
        // A source without an end: only the stop can end this stream.
        move || synthetic_host(host, None).run(&stop)
    });

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Once a frame has arrived the host is past the greeting and streaming.
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut client), Some(Message::Video(_))));
    stop.request();
    // The frames already on their way, then the close.
    messages_until_the_close(&mut client);

    let summary = host.finished().unwrap();
    assert!(summary.frames_sent >= 1);
}

#[test]
fn a_host_stopped_before_its_client_greets_closes_without_streaming() {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    stop.request();

    let summary = synthetic_host(host, None).run(&stop).unwrap();

    assert_eq!((summary.frames_sent, summary.frames_skipped), (0, 0));
    let messages = messages_until_the_close(&mut client);
    assert!(
        matches!(messages[..], [Message::Hello { .. }]),
        "the client received {messages:?}"
    );
}

#[test]
fn a_host_sends_a_frame_anyway_once_it_has_skipped_for_long() {
    // A connection that stays congested may belong to a client that takes
    // nothing any more, and only a send finds that out.
    let frames_tried = Arc::new(AtomicU32::new(0));
    let connection = Connection {
        sender: Box::new(ScriptedLink {
            congested: true,
            refusal: || TransportError::Lost("the peer stopped taking data".to_owned()),
            frames_tried: Arc::clone(&frames_tried),
        }),
        receiver: Box::new(QuietClient::that_stays()),
        route: Route::default(),
    };
    let started = std::time::Instant::now();

    let outcome = start_host(synthetic_host(connection, None)).finished();

    assert!(
        matches!(
            outcome,
            Err(SessionError::Transport(TransportError::Lost(_)))
        ),
        "the stream ended with {outcome:?}"
    );
    assert_eq!(frames_tried.load(Ordering::Relaxed), 1);
    // It skipped first, for as long as a congested connection deserves.
    let skipped_for = started.elapsed();
    assert!(
        skipped_for >= Duration::from_secs(1),
        "a frame was sent after only {skipped_for:?}"
    );
}

#[test]
fn a_frame_captured_while_a_stop_was_requested_is_not_sent() {
    let frames_tried = Arc::new(AtomicU32::new(0));
    let connection = Connection {
        sender: Box::new(ScriptedLink {
            congested: false,
            refusal: || TransportError::Closed,
            frames_tried: Arc::clone(&frames_tried),
        }),
        receiver: Box::new(QuietClient::that_stays()),
        route: Route::default(),
    };
    let stop = StopSignal::new();
    let capturer = StopsWhileCapturing {
        inner: synthetic_capturer(None),
        stop: stop.clone(),
    };
    let pipeline = HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], connection);

    let summary = in_background(move || pipeline.run(&stop))
        .finished()
        .unwrap();

    assert_eq!(summary.frames_sent, 0);
    assert_eq!(frames_tried.load(Ordering::Relaxed), 0);
}

#[test]
fn a_frame_that_cannot_be_sent_is_not_taken_for_a_client_that_left() {
    // The client leaves just then, as far as the receiving half can tell.
    // It still is the frame that failed, and for a reason of its own.
    let frames_tried = Arc::new(AtomicU32::new(0));
    let connection = Connection {
        sender: Box::new(ScriptedLink {
            congested: false,
            refusal: || TransportError::MessageTooLarge { len: 2, limit: 1 },
            frames_tried: Arc::clone(&frames_tried),
        }),
        receiver: Box::new(QuietClient::that_leaves_after(&frames_tried)),
        route: Route::default(),
    };

    let outcome = start_host(synthetic_host(connection, None)).finished();

    assert!(
        matches!(
            outcome,
            Err(SessionError::Transport(
                TransportError::MessageTooLarge { .. }
            ))
        ),
        "the stream ended with {outcome:?}"
    );
}

/// A host that streams a screen that does not change, and the client the
/// test plays for it, greeted on both sides.
fn host_of_a_still_screen(
    stop: &StopSignal,
) -> (Background<Result<HostSummary, SessionError>>, Connection) {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = stop.clone();
    let host = in_background(move || {
        HostPipeline::new(Box::new(Still::screen()), vec![Box::new(RawEncoder)], host).run(&stop)
    });

    client.sender.send(Delivery::Reliable, greeting()).unwrap();
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    (host, client)
}

#[test]
fn a_client_that_says_much_at_once_is_served_at_once_while_the_screen_stands_still() {
    // With one message served for each wait for a frame, this many took two
    // seconds, and a client that never stopped fell ever further behind.
    const PINGS: u64 = 40;
    let stop = StopSignal::new();
    let (host, client) = host_of_a_still_screen(&stop);
    let Connection {
        mut sender,
        mut receiver,
        ..
    } = client;
    let started = Instant::now();

    // On a thread of its own: there is room for fewer than that on the way.
    let asking = thread::spawn(move || {
        for index in 0..PINGS {
            let ping = Message::Ping {
                asked: Duration::from_micros(index),
            };
            sender.send(Delivery::Reliable, ping.encode()).unwrap();
        }
        sender
    });
    let answered: Vec<Message> = (0..PINGS)
        .map(|_| match receiver.recv(PATIENCE).unwrap() {
            Received::Message(bytes, _) => Message::decode(bytes).unwrap(),
            other => panic!("expected an answer, got {other:?}"),
        })
        .collect();

    let took = started.elapsed();
    // Kept until the host has ended: without it the client would be lost.
    let _sender = asking.join().unwrap();
    // Before anything is checked: a check that fails must not leave the
    // host running.
    stop.request();
    host.finished().unwrap();
    let in_order = answered.iter().zip(0..).all(|(answer, index)| {
        matches!(answer, Message::Pong { asked, .. } if *asked == Duration::from_micros(index))
    });
    assert!(in_order, "the client was answered {answered:?}");
    assert!(took < Duration::from_secs(1), "the answers took {took:?}");
}

#[test]
fn a_host_is_stopped_while_its_source_has_nothing_new() {
    let stop = StopSignal::new();
    let (host, mut client) = host_of_a_still_screen(&stop);

    stop.request();

    let summary = host.finished().unwrap();
    assert_eq!(summary.frames_sent, 0);
    assert_eq!(next_message(&mut client), None, "the host did not close");
}

#[test]
fn a_host_notices_that_its_client_left_while_its_source_has_nothing_new() {
    let (host, mut client) = host_of_a_still_screen(&StopSignal::new());

    client.sender.close().unwrap();

    let summary = host.finished().unwrap();
    assert_eq!(summary.frames_sent, 0);
}

#[test]
fn a_stopped_client_leaves_with_an_orderly_close_while_nothing_arrives() {
    let (mut host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = start_stoppable_client(client, renderer, &stop);

    for message in [greeting(), video_message(0)] {
        host.sender.send(Delivery::Reliable, message).unwrap();
    }
    // With the frame on screen the client is past the greeting, waiting for
    // a host that sends nothing more and does not leave either.
    assert!(
        eventually(|| presented.lock().unwrap().len() == 1),
        "the client never presented the frame"
    );
    stop.request();

    let summary = client.finished().unwrap();
    assert_eq!((summary.frames_presented, summary.frames_lost), (1, 0));
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_client_stopped_while_it_waits_for_the_greeting_leaves_too() {
    let (mut host, client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    let client = start_stoppable_client(client, NullRenderer, &stop);

    // The client has greeted and now waits for a host that never does.
    assert!(matches!(
        next_message(&mut host),
        Some(Message::Hello { .. })
    ));
    stop.request();

    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_presented, 0);
    assert_eq!(next_message(&mut host), None, "the client did not close");
}

#[test]
fn a_client_is_stopped_even_while_frames_keep_arriving() {
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let stop = StopSignal::new();
    let client = start_stoppable_client(client, renderer, &stop);
    // A source without an end, which never leaves the client waiting long.
    let host = start_host(synthetic_host(host, None));

    assert!(
        eventually(|| presented.lock().unwrap().len() >= 3),
        "the stream never started"
    );
    stop.request();

    let summary = client.finished().unwrap();
    assert!(summary.frames_presented >= 3);
    // The host ends as well, and without an error: its client left in order.
    host.finished().unwrap();
}

#[test]
fn a_connection_that_is_idle_for_long_is_not_a_failure() {
    let (mut host, client) = loopback::pair(ROOMY);
    let client = start_client(client, NullRenderer);

    host.sender.send(Delivery::Reliable, greeting()).unwrap();
    // Several times longer than the client waits before it looks at its
    // stop signal: running out of that time must not end the stream.
    thread::sleep(Duration::from_millis(300));
    host.sender
        .send(Delivery::Reliable, video_message(0))
        .unwrap();
    host.sender.close().unwrap();

    let summary = client.finished().unwrap();
    assert_eq!((summary.frames_presented, summary.frames_lost), (1, 0));
}
