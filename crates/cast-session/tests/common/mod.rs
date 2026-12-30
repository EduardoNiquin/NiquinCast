//! Helpers shared by the end-to-end test files.

#![allow(dead_code, reason = "each test file uses only part of these helpers")]

pub(crate) mod links;
pub(crate) mod serving;
pub(crate) mod window;

use std::collections::VecDeque;
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig, test_pattern};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_codec::{CodecError, Decoder, Encoder};
use cast_frame::{Codec, EncodedFrame, Frame, FrameBuffer, PixelFormat, Size};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_render::backend::null::NullRenderer;
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{
    ClientPipeline, ClientSummary, HostPipeline, HostSummary, SessionError, StopSignal,
};
use cast_transport::backend::loopback;
use cast_transport::{
    Connection, Delivery, HangUp, MessageReceiver, MessageSender, PromptSender, Received,
    TransportError,
};

pub(crate) const SIZE: Size = Size::new(16, 9);
/// High enough to keep the paced tests fast; one frame per millisecond.
pub(crate) const FRAME_RATE: NonZeroU32 = NonZeroU32::new(1000).unwrap();

/// Longer than anything a test waits for: one that waits it out has failed.
pub(crate) const PATIENCE: Duration = Duration::from_secs(10);

/// What the renderer was asked to present, copied out of the frame.
pub(crate) struct Presented {
    pub(crate) size: Size,
    pub(crate) pts: Duration,
    pub(crate) pixels: Vec<u8>,
}

/// More frames than any test presents: a pipeline that goes on past it was
/// not stopped, and must not fill the memory while nobody looks.
const MOST_FRAMES_RECORDED: usize = 50_000;

/// Keeps every presented frame, and every caption, so the test can inspect
/// them afterwards.
#[derive(Default)]
pub(crate) struct RecordingRenderer {
    pub(crate) presented: Arc<Mutex<Vec<Presented>>>,
    pub(crate) captions: Arc<Mutex<Vec<String>>>,
}

impl Renderer for RecordingRenderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let pixels = match frame.buffer() {
            FrameBuffer::Cpu(buffer) => buffer.rows().flatten().copied().collect(),
            FrameBuffer::Yuv420(planes) => planes.luma().to_vec(),
            // No decoder in these tests is given a graphics card.
            FrameBuffer::Gpu(_) => panic!("a picture on the graphics card was presented"),
        };
        let presented = Presented {
            size: frame.size(),
            pts: frame.pts(),
            pixels,
        };
        let mut recorded = self.presented.lock().unwrap();
        assert!(
            recorded.len() < MOST_FRAMES_RECORDED,
            "the pipeline went on presenting after its test was over"
        );
        recorded.push(presented);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn caption(&mut self, caption: &str) -> Result<(), RenderError> {
        self.captions.lock().unwrap().push(caption.to_owned());
        Ok(())
    }
}

/// A source of the synthetic test pattern.
pub(crate) fn synthetic_capturer(frame_limit: Option<u64>) -> SyntheticCapturer {
    let config = SyntheticConfig {
        size: SIZE,
        frame_rate: FRAME_RATE,
        frame_limit,
    };
    SyntheticCapturer::new(config).unwrap()
}

/// A host that streams the synthetic test pattern through the raw codec.
pub(crate) fn synthetic_host(connection: Connection, frame_limit: Option<u64>) -> HostPipeline {
    let capturer = synthetic_capturer(frame_limit);
    HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], connection)
}

/// The index of the synthetic frame each of `presented` shows, by its
/// timestamp.
pub(crate) fn frame_indices(presented: &[Presented]) -> Vec<u64> {
    presented
        .iter()
        .map(|frame| u64::try_from(frame.pts.as_millis()).unwrap())
        .collect()
}

/// The timestamp the synthetic host gives to the frame at `index`.
pub(crate) fn pts_of(index: u64) -> Duration {
    Duration::from_millis(index)
}

/// The video message the synthetic host sends for the frame at `index`.
pub(crate) fn video_message(index: u64) -> Vec<u8> {
    let pixels = test_pattern(SIZE, index);
    let frame = Frame::from_packed(SIZE, PixelFormat::Bgra8, pixels, pts_of(index)).unwrap();
    let frame = RawEncoder.encode(&frame).unwrap();
    Message::Video(VideoPacket {
        sequence: index,
        // Raw pixels depend on no frame.
        independent_from: 0,
        sent: pts_of(index),
        frame,
    })
    .encode()
}

/// Checks that `presented` are exactly the synthetic frames at `indices`.
pub(crate) fn assert_presented(presented: &[Presented], indices: &[u64]) {
    assert_eq!(
        frame_indices(presented),
        indices,
        "the wrong frames were presented"
    );
    assert_intact(presented);
}

/// Checks that each of `presented` is a synthetic frame as its host made
/// it.
pub(crate) fn assert_intact(presented: &[Presented]) {
    for (frame, index) in presented.iter().zip(frame_indices(presented)) {
        assert_eq!(frame.size, SIZE, "frame {index} changed size");
        assert_eq!(
            frame.pixels,
            test_pattern(SIZE, index),
            "frame {index} was altered"
        );
    }
}

/// Checks that `presented` is what a client may show of a stream of `sent`
/// frames that all arrived: some of them in the order they were sent, the
/// last one among them, each as its host made it.
///
/// Which frames those are is not for a test to say: a renderer is handed
/// the newest frame, and how many it misses depends on how fast it is.
pub(crate) fn assert_shows_the_stream(presented: &[Presented], sent: u64) {
    let indices = frame_indices(presented);
    assert!(
        indices.is_sorted_by(|earlier, later| earlier < later),
        "frames were presented out of order: {indices:?}"
    );
    assert_eq!(
        indices.last().copied(),
        sent.checked_sub(1),
        "the last frame was not the last one presented: {indices:?}"
    );
    assert_intact(presented);
}

/// The next message `connection` receives, or `None` at its orderly end.
///
/// Pings are left out: a client asks what the clock reads when it sees
/// fit, and most tests have nothing to say about when. Those that do use
/// [`next_message_or_ping`].
pub(crate) fn next_message(connection: &mut Connection) -> Option<Message> {
    loop {
        match next_message_or_ping(connection) {
            Some(Message::Ping { .. }) => {}
            message => return message,
        }
    }
}

/// The next message `connection` receives, whatever it is, or `None` at
/// its orderly end.
pub(crate) fn next_message_or_ping(connection: &mut Connection) -> Option<Message> {
    match connection.receiver.recv(PATIENCE).unwrap() {
        Received::Message(bytes, _) => Some(Message::decode(bytes).unwrap()),
        Received::Ended => None,
        Received::TimedOut => panic!("nothing arrived in {PATIENCE:?}"),
    }
}

/// Every message `connection` receives until its orderly end, which must
/// come: a peer that never closes fails the test instead of hanging it.
pub(crate) fn messages_until_the_close(connection: &mut Connection) -> Vec<Message> {
    let deadline = Instant::now() + PATIENCE;
    let mut messages = Vec::new();
    while let Some(message) = next_message(connection) {
        assert!(Instant::now() < deadline, "the peer never closed");
        messages.push(message);
    }
    messages
}

/// Work running on another thread, which a test can give up waiting for.
pub(crate) struct Background<T>(mpsc::Receiver<T>);

/// Runs `work` on another thread.
pub(crate) fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Background<T> {
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        // Nobody is waiting if the test has already failed.
        let _ = done.send(work());
    });
    Background(result)
}

impl<T> Background<T> {
    /// The result of the work, which must come: a pipeline that does not end
    /// fails its test instead of hanging it.
    pub(crate) fn finished(self) -> T {
        self.0
            .recv_timeout(PATIENCE)
            .expect("the work did not end, or it panicked")
    }
}

/// Starts `host` on another thread, to run until its stream ends.
pub(crate) fn start_host(host: HostPipeline) -> Background<Result<HostSummary, SessionError>> {
    in_background(move || host.run(&StopSignal::new()))
}

/// Starts a client that presents the stream of `connection` on `renderer`,
/// to run until its stream ends.
pub(crate) fn start_client(
    connection: Connection,
    renderer: impl Renderer + Send + 'static,
) -> Background<Result<ClientSummary, SessionError>> {
    start_stoppable_client(connection, renderer, &StopSignal::new())
}

/// Like [`start_client`], for a client that also ends when `stop` is
/// requested.
pub(crate) fn start_stoppable_client(
    connection: Connection,
    renderer: impl Renderer + Send + 'static,
    stop: &StopSignal,
) -> Background<Result<ClientSummary, SessionError>> {
    let stop = stop.clone();
    // A pipeline stays on the thread that built it: it holds a renderer,
    // which belongs to one thread.
    in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(renderer)).run(&stop)
    })
}

/// Waits for something that happens in the background, within reason.
pub(crate) fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(1));
    }
    false
}

/// What a scripted connection is hung up on with, which takes no notice.
struct Nothing;

impl HangUp for Nothing {
    fn hang_up(&self) {}
}

/// The sending half of a client whose host hears its greeting and nothing
/// after it: the connection fails to take the rest.
#[derive(Default)]
pub(crate) struct OnlyGreets {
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

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(Nothing)
    }

    fn close(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

/// A message as the transport hands it over, and when it says the message
/// arrived.
pub(crate) type Arrived = (Vec<u8>, Instant);

/// The receiving half of a client, to which its test hands messages a batch
/// at a time: every message of a batch has arrived by the time the client
/// looks, and arrived when the test says.
///
/// The stream ends in order when the test lets go of its end.
pub(crate) struct Batches {
    batches: mpsc::Receiver<Vec<Arrived>>,
    arrived: VecDeque<Arrived>,
}

impl MessageReceiver for Batches {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        if self.arrived.is_empty() {
            match self.batches.recv_timeout(timeout) {
                Ok(batch) => self.arrived.extend(batch),
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(Received::TimedOut),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Received::Ended),
            }
        }
        Ok(match self.arrived.pop_front() {
            Some((message, arrived)) => Received::Message(message, arrived),
            None => Received::TimedOut,
        })
    }
}

/// A host played by a test, which hands its client messages a batch at a
/// time, each arrived when the test says, and hears what the client says
/// over a connection of its own.
pub(crate) struct BatchingHost {
    batches: mpsc::Sender<Vec<Arrived>>,
    /// What the client says.
    pub(crate) hears: Connection,
}

impl BatchingHost {
    /// A host, and the connection its client uses.
    pub(crate) fn with_client() -> (Self, Connection) {
        let (batches, taken) = mpsc::channel();
        let room = NonZeroUsize::new(1_024).unwrap();
        let (hears, client) = loopback::pair(room);
        let client = Connection {
            sender: client.sender,
            receiver: Box::new(Batches {
                batches: taken,
                arrived: VecDeque::new(),
            }),
            route: client.route,
        };
        (Self { batches, hears }, client)
    }

    /// Hands the client `batch` at once.
    pub(crate) fn hand(&self, batch: Vec<Arrived>) {
        // Nobody is waiting if the client has already failed.
        let _ = self.batches.send(batch);
    }

    /// Closes the stream in order.
    pub(crate) fn close(self) -> Connection {
        self.hears
    }
}

/// A decoder of `codec` that makes the same small picture of every frame,
/// and notes the timestamp of each.
pub(crate) struct Noting {
    pub(crate) codec: Codec,
    pub(crate) decoded: Arc<Mutex<Vec<Duration>>>,
}

impl Decoder for Noting {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        let mut decoded = self.decoded.lock().unwrap();
        assert!(
            decoded.len() < MOST_FRAMES_RECORDED,
            "the pipeline went on decoding after its test was over"
        );
        decoded.push(frame.pts);
        let pixels = vec![0; 4];
        Ok(Some(Frame::from_packed(
            Size::new(1, 1),
            PixelFormat::Bgrx8,
            pixels,
            frame.pts,
        )?))
    }
}

/// What the frames handed to a [`NotingClient`] are made of: not a
/// picture, which its decoder does not look at.
pub(crate) fn encoded(codec: Codec, keyframe: bool, pts: Duration) -> EncodedFrame {
    EncodedFrame {
        codec,
        keyframe,
        pts,
        data: vec![0; 16].into(),
    }
}

/// The frame numbered `sequence` of a stream of `codec`, captured `pts`
/// into the stream, which arrived at `arrived`.
pub(crate) fn video_frame(
    codec: Codec,
    sequence: u64,
    keyframe: bool,
    pts: Duration,
    arrived: Instant,
) -> Arrived {
    let frame = encoded(codec, keyframe, pts);
    let packet = VideoPacket {
        sequence,
        independent_from: if keyframe { 0 } else { sequence },
        sent: pts,
        frame,
    };
    (Message::Video(packet).encode(), arrived)
}

/// A moment `ago` before now.
pub(crate) fn before_now(ago: Duration) -> Instant {
    Instant::now().checked_sub(ago).unwrap()
}

/// A client of a stream of `codec` whose decoder notes what it decodes,
/// and the host the test plays for it, which has greeted it.
pub(crate) struct NotingClient {
    pub(crate) codec: Codec,
    pub(crate) host: BatchingHost,
    decoded: Arc<Mutex<Vec<Duration>>>,
    run: Background<Result<ClientSummary, SessionError>>,
}

impl NotingClient {
    pub(crate) fn greeted(codec: Codec) -> Self {
        let (mut host, connection) = BatchingHost::with_client();
        let codecs = vec![codec];
        let decoded = Arc::default();
        let noting = Noting {
            codec,
            decoded: Arc::clone(&decoded),
        };
        let run = in_background(move || {
            let decoders: Vec<Box<dyn Decoder>> = vec![Box::new(noting)];
            ClientPipeline::new(connection, decoders, Box::new(NullRenderer))
                .run(&StopSignal::new())
        });
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
            codecs,
            window: None,
        };
        host.hand(vec![(hello.encode(), Instant::now())]);
        assert!(matches!(
            next_message(&mut host.hears),
            Some(Message::Hello { .. })
        ));
        Self {
            codec,
            host,
            decoded,
            run,
        }
    }

    /// The timestamps of the frames decoded so far, in milliseconds.
    pub(crate) fn decoded(&self) -> Vec<u128> {
        let decoded = self.decoded.lock().unwrap();
        decoded.iter().map(Duration::as_millis).collect()
    }

    /// Ends the stream. Returns how the client ended, and what it said
    /// afterwards that the test has not heard, its pings aside.
    pub(crate) fn closed(self) -> (ClientSummary, Vec<u128>, Vec<Message>) {
        let mut hears = self.host.close();
        let summary = self.run.finished().unwrap();
        let mut said = Vec::new();
        while let Ok(Received::Message(bytes, _)) = hears.receiver.recv(Duration::ZERO) {
            said.push(Message::decode(bytes).unwrap());
        }
        said.retain(|message| !matches!(message, Message::Ping { .. }));
        let decoded = self.decoded.lock().unwrap();
        let decoded = decoded.iter().map(Duration::as_millis).collect();
        (summary, decoded, said)
    }

    /// Waits for the client to ask for a keyframe, and for nothing else
    /// but its pings.
    pub(crate) fn asks_for_a_keyframe(&mut self) {
        let said = next_message(&mut self.host.hears);
        assert_eq!(said, Some(Message::KeyframeRequest));
    }

    /// Waits for the client to ask for a frame that depends on none from
    /// `since` on, and for nothing else but its pings.
    pub(crate) fn asks_for_one_independent_from(&mut self, since: u64) {
        let said = next_message(&mut self.host.hears);
        assert_eq!(said, Some(Message::Missing { since }));
    }
}

/// A frame as it reached a client.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Crossed {
    pub(crate) sequence: u64,
    /// When it was captured, by the clock of its host.
    pub(crate) pts: Duration,
    /// When its host sent it, by the same clock.
    pub(crate) sent: Duration,
    pub(crate) keyframe: bool,
    /// The bytes of its payload.
    pub(crate) bytes: usize,
}

/// What crossed the connection of a client, each way.
#[derive(Clone, Default)]
pub(crate) struct Crossings {
    /// The frames that reached the client, in the order they did.
    pub(crate) frames: Arc<Mutex<Vec<Crossed>>>,
    /// What the client said to its host, and when, its pings aside.
    pub(crate) said: Arc<Mutex<Vec<(Instant, Message)>>>,
}

impl Crossings {
    /// What the client said so far, its pings aside.
    pub(crate) fn said(&self) -> Vec<(Instant, Message)> {
        self.said.lock().unwrap().clone()
    }

    /// The frames that reached the client so far.
    pub(crate) fn frames(&self) -> Vec<Crossed> {
        self.frames.lock().unwrap().clone()
    }
}

/// `connection`, the connection of a client, with what crosses it noted
/// in the [`Crossings`] returned with it.
pub(crate) fn watched(connection: Connection) -> (Connection, Crossings) {
    let crossings = Crossings::default();
    let connection = Connection {
        sender: Box::new(WatchedSender {
            inner: connection.sender,
            said: Arc::clone(&crossings.said),
        }),
        receiver: Box::new(WatchedReceiver {
            inner: connection.receiver,
            frames: Arc::clone(&crossings.frames),
        }),
        route: connection.route,
    };
    (connection, crossings)
}

struct WatchedSender {
    inner: Box<dyn MessageSender>,
    said: Arc<Mutex<Vec<(Instant, Message)>>>,
}

impl MessageSender for WatchedSender {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        let decoded = Message::decode(message.clone()).unwrap();
        if !matches!(decoded, Message::Ping { .. }) {
            let mut said = self.said.lock().unwrap();
            assert!(
                said.len() < MOST_FRAMES_RECORDED,
                "the client went on talking after its test was over"
            );
            said.push((Instant::now(), decoded));
        }
        self.inner.send(delivery, message)
    }

    fn is_congested(&mut self) -> bool {
        self.inner.is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        self.inner.capacity()
    }

    fn was_interrupted(&mut self) -> bool {
        self.inner.was_interrupted()
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        self.inner.prompt()
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        self.inner.hang_up()
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close()
    }
}

struct WatchedReceiver {
    inner: Box<dyn MessageReceiver>,
    frames: Arc<Mutex<Vec<Crossed>>>,
}

impl MessageReceiver for WatchedReceiver {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        let received = self.inner.recv(timeout)?;
        if let Received::Message(bytes, _) = &received
            && let Ok(Message::Video(packet)) = Message::decode(bytes.clone())
        {
            let mut frames = self.frames.lock().unwrap();
            assert!(
                frames.len() < MOST_FRAMES_RECORDED,
                "the pipeline went on receiving after its test was over"
            );
            frames.push(Crossed {
                sequence: packet.sequence,
                pts: packet.frame.pts,
                sent: packet.sent,
                keyframe: packet.frame.keyframe,
                bytes: packet.frame.data.len(),
            });
        }
        Ok(received)
    }
}

/// A thread that sees how long this machine holds it up: it sleeps for a
/// millisecond at a time and notes how late it wakes.
pub(crate) struct Pauses {
    watching: Arc<AtomicBool>,
    thread: JoinHandle<Duration>,
}

impl Pauses {
    pub(crate) fn watch() -> Self {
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
    pub(crate) fn longest(self) -> Duration {
        self.watching.store(false, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

/// Passes on what the two ends say to each other, until one is gone, and
/// returns how much that was.
pub(crate) fn pass_on(mut host: Connection, mut client: Connection) -> usize {
    const SHORT: Duration = Duration::from_millis(5);
    let mut passed = 0;
    let mut pass = |from: &mut Connection, to: &mut Connection| match from.receiver.recv(SHORT) {
        Ok(Received::Message(message, _)) => {
            passed += 1;
            to.sender.send(Delivery::Reliable, message).is_ok()
        }
        Ok(Received::TimedOut) => true,
        Ok(Received::Ended) | Err(_) => false,
    };
    while pass(&mut host, &mut client) && pass(&mut client, &mut host) {}
    passed
}
