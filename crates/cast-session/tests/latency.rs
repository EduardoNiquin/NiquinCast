//! End-to-end checks of what the two pipelines measure: how old a frame is
//! when it is shown, and the exchange that relates their clocks.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_codec::{CodecError, Decoder, Encoder, Target};
use cast_core::going::By;
use cast_frame::{Codec, EncodedFrame, Frame, PixelFormat};
use cast_proto::{Message, PROTOCOL_VERSION, VideoPacket};
use cast_render::backend::null::NullRenderer;
use cast_render::{OnScreen, RenderError, Renderer, Shown, SurfaceState};
use cast_session::{ClientPipeline, ClientSummary, HostPipeline, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, Received};

use crate::common::{
    Background, PATIENCE, RecordingRenderer, SIZE, eventually, in_background, next_message,
    next_message_or_ping, start_client, start_host, start_stoppable_client, synthetic_capturer,
    synthetic_host,
};

/// Room for everything a test sends before anybody reads it.
const ROOMY: NonZeroUsize = NonZeroUsize::new(64).unwrap();

/// What the clock of the host the tests play reads when a test starts: far
/// from what the clock of its client reads, as two machines' are.
const HOST_CLOCK_AT_START: Duration = Duration::from_secs(3600);

/// More than a pipeline in one process takes to move a frame, and far less
/// than what a wrong sum of the times above would give.
const SLACK: Duration = Duration::from_secs(2);

const MS: Duration = Duration::from_millis(1);

fn send(connection: &mut Connection, message: &Message) {
    connection
        .sender
        .send(Delivery::Reliable, message.encode())
        .unwrap();
}

fn greet(connection: &mut Connection) {
    let codecs = vec![Codec::Raw];
    let version = PROTOCOL_VERSION;
    send(
        connection,
        &Message::Hello {
            version,
            codecs,
            window: None,
        },
    );
}

/// A host played by the test, whose stream clock is its own.
struct Host {
    connection: Connection,
    started: Instant,
    frames_sent: u64,
}

impl Host {
    /// Greets `connection` and takes the greeting of its client.
    fn greeting(mut connection: Connection) -> Self {
        greet(&mut connection);
        let greeting = next_message(&mut connection);
        assert!(matches!(greeting, Some(Message::Hello { .. })));
        Self {
            connection,
            started: Instant::now(),
            frames_sent: 0,
        }
    }

    fn clock(&self) -> Duration {
        HOST_CLOCK_AT_START + self.started.elapsed()
    }

    /// The answer to the ping stamped `asked`, from a host that heard it
    /// `held` ago and answers now.
    fn pong_after(&self, asked: Duration, held: Duration) -> Message {
        let answered = self.clock();
        Message::Pong {
            asked,
            heard: answered.saturating_sub(held),
            answered,
        }
    }

    /// Waits for the next ping of the client and answers it at once.
    /// Returns what the client stamped it with.
    fn answer_a_ping(&mut self) -> Duration {
        self.answer_a_ping_after(Duration::ZERO)
    }

    /// Waits for the next ping of the client and answers it `wait` after
    /// it arrived, as a host whose way takes that long would seem to.
    /// Returns what the client stamped it with.
    fn answer_a_ping_after(&mut self, wait: Duration) -> Duration {
        let Some(Message::Ping { asked }) = next_message_or_ping(&mut self.connection) else {
            panic!("the client said something other than a ping");
        };
        thread::sleep(wait);
        let pong = self.pong_after(asked, Duration::ZERO);
        send(&mut self.connection, &pong);
        asked
    }

    /// Sends a keyframe that was captured `captured_ago` and handed to the
    /// transport `sent_ago`.
    fn send_a_frame(&mut self, captured_ago: Duration, sent_ago: Duration) {
        let now = self.clock();
        let pixels = vec![0; Frame::packed_len(SIZE, PixelFormat::Bgra8).unwrap()];
        let frame = Frame::from_packed(
            SIZE,
            PixelFormat::Bgra8,
            pixels,
            now.saturating_sub(captured_ago),
        )
        .unwrap();
        let packet = VideoPacket {
            sequence: self.frames_sent,
            independent_from: 0,
            sent: now.saturating_sub(sent_ago),
            frame: RawEncoder.encode(&frame).unwrap(),
        };
        self.frames_sent += 1;
        send(&mut self.connection, &Message::Video(packet));
    }

    fn close(&mut self) {
        self.connection.sender.close().unwrap();
    }
}

type Client = Background<Result<ClientSummary, SessionError>>;

/// A client that shows nothing, and the host the test plays for it.
fn client_and_its_host() -> (Client, Host) {
    let (host, client) = loopback::pair(ROOMY);
    let client = start_client(client, NullRenderer);
    (client, Host::greeting(host))
}

#[test]
fn a_client_asks_what_the_clock_reads_as_its_stream_starts_and_after_each_answer() {
    let (client, mut host) = client_and_its_host();

    let first = host.answer_a_ping();
    let answered = Instant::now();
    let second = host.answer_a_ping();
    let between = answered.elapsed();
    host.close();

    client.finished().unwrap();
    assert!(second > first, "{second:?} did not follow {first:?}");
    // Not before the time the protocol gives, and soon after it.
    let interval = Duration::from_millis(500);
    assert!(between + 5 * MS >= interval, "it asked after {between:?}");
    assert!(between < interval + SLACK, "it asked after {between:?}");
}

#[test]
fn a_client_does_not_ask_again_while_its_host_has_not_answered() {
    let (client, mut host) = client_and_its_host();
    let ping = next_message_or_ping(&mut host.connection);
    assert!(matches!(ping, Some(Message::Ping { .. })));

    // Longer than a client waits between an answer and its next ping.
    thread::sleep(Duration::from_millis(700));
    host.close();

    client.finished().unwrap();
    // Whatever became of the connection, the client said no more on it.
    let said = host.connection.receiver.recv(Duration::ZERO);
    assert!(
        !matches!(said, Ok(Received::Message(..))),
        "the client said {said:?}"
    );
}

#[test]
fn the_latency_of_a_frame_is_its_age_by_the_clock_of_its_host() {
    // Long with its host and short on the way: a client that took one for
    // the other, or counted either twice, would be seconds off.
    let captured_ago = Duration::from_secs(3);
    let (client, mut host) = client_and_its_host();
    host.answer_a_ping();

    host.send_a_frame(captured_ago, 100 * MS);
    host.close();

    let summary = client.finished().unwrap();
    let latency = summary.latency.expect("no latency was measured");
    assert_eq!(summary.frames_presented, 1);
    assert!(latency >= captured_ago, "measured {latency:?}");
    assert!(latency < captured_ago + SLACK, "measured {latency:?}");
}

#[test]
fn the_time_a_host_takes_to_answer_a_ping_is_not_taken_for_the_way() {
    let held = 400 * MS;
    let (client, mut host) = client_and_its_host();
    let Some(Message::Ping { asked }) = next_message_or_ping(&mut host.connection) else {
        panic!("the client said something other than a ping");
    };
    // A host that is busy when the ping arrives.
    thread::sleep(held);
    let pong = host.pong_after(asked, held);
    send(&mut host.connection, &pong);

    host.send_a_frame(Duration::ZERO, Duration::ZERO);
    host.close();

    // Had the client taken those 400 ms for the way, it would hold the
    // clock of its host for 200 ms off, and the frame for that much older
    // than it is.
    let latency = client.finished().unwrap().latency.unwrap();
    assert!(latency < held / 4, "measured {latency:?}");
}

#[test]
fn a_frame_is_shown_although_nothing_is_known_yet_of_the_clock_of_its_host() {
    let (client, mut host) = client_and_its_host();

    // The host answers no ping: its clock stays unknown.
    host.send_a_frame(150 * MS, 100 * MS);
    host.close();

    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_presented, 1);
    assert_eq!(summary.latency, None);
}

/// A renderer that takes its time to show a frame.
struct Slow(Duration);

impl Renderer for Slow {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        thread::sleep(self.0);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }
}

#[test]
fn the_time_it_takes_to_show_a_frame_counts_towards_its_latency() {
    let showing = 80 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let client = start_client(client, Slow(showing));
    let mut host = Host::greeting(host);
    host.answer_a_ping();

    host.send_a_frame(Duration::ZERO, Duration::ZERO);
    host.close();

    let latency = client.finished().unwrap().latency.unwrap();
    assert!(latency >= showing, "measured {latency:?}");
    assert!(latency < showing + SLACK, "measured {latency:?}");
}

/// A renderer whose system says that each frame reached the screen a
/// while after the renderer had taken it.
struct Delayed {
    /// How long after.
    by: Duration,
    presented: u64,
    shown: Option<Shown>,
}

impl Renderer for Delayed {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        self.presented += 1;
        self.shown = Some(Shown {
            frame: self.presented,
            at: Instant::now() + self.by,
            every: None,
        });
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn on_screen(&mut self) -> OnScreen {
        OnScreen::Told(self.shown)
    }
}

#[test]
fn the_time_a_frame_takes_to_reach_the_screen_counts_towards_its_latency() {
    let to_the_screen = 400 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let renderer = Delayed {
        by: to_the_screen,
        presented: 0,
        shown: None,
    };
    let client = start_client(client, renderer);
    let mut host = Host::greeting(host);
    host.answer_a_ping();

    host.send_a_frame(Duration::ZERO, Duration::ZERO);
    host.close();

    let latency = client.finished().unwrap().latency.unwrap();
    assert!(latency >= to_the_screen, "measured {latency:?}");
    assert!(latency < to_the_screen + SLACK, "measured {latency:?}");
}

#[test]
fn a_frame_the_system_does_not_date_is_shown_but_not_measured() {
    let (host, client) = loopback::pair(ROOMY);
    // A system that says when frames reach the screen, and never names
    // this one.
    let renderer = Delayed {
        by: Duration::ZERO,
        presented: 0,
        shown: None,
    };
    let client = start_client(client, NeverDated(renderer));
    let mut host = Host::greeting(host);
    host.answer_a_ping();

    host.send_a_frame(Duration::ZERO, Duration::ZERO);
    host.close();

    let summary = client.finished().unwrap();
    assert_eq!(summary.frames_presented, 1);
    assert_eq!(summary.latency, None);
}

/// A renderer whose system says when frames reach the screen, and has not
/// yet said it of any.
struct NeverDated(Delayed);

impl Renderer for NeverDated {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        self.0.present(frame)
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        self.0.attend()
    }

    fn on_screen(&mut self) -> OnScreen {
        OnScreen::Told(None)
    }
}

/// A decoder that takes its time over every frame.
struct SlowDecoder(Duration);

impl Decoder for SlowDecoder {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        thread::sleep(self.0);
        RawDecoder.decode(frame)
    }
}

#[test]
fn what_arrives_while_the_decoder_is_busy_arrived_then_and_not_when_it_was_looked_at() {
    let decoding = 300 * MS;
    // Long enough on the way for half the time the decoder takes to show
    // in it, were the clocks related wrongly.
    let on_the_way = 400 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let client = in_background(move || {
        let decoder = Box::new(SlowDecoder(decoding));
        ClientPipeline::new(client, vec![decoder], Box::new(NullRenderer)).run(&StopSignal::new())
    });
    let mut host = Host::greeting(host);
    let Some(Message::Ping { asked }) = next_message_or_ping(&mut host.connection) else {
        panic!("the client said something other than a ping");
    };

    // The first frame keeps the decoder busy while the answer to the ping
    // and the second frame arrive. Nothing was known of the clock when the
    // first one came, so the second alone is measured.
    host.send_a_frame(Duration::ZERO, Duration::ZERO);
    let pong = host.pong_after(asked, Duration::ZERO);
    send(&mut host.connection, &pong);
    host.send_a_frame(on_the_way, on_the_way);
    host.close();

    // The second frame waited for the decoder and then went through it.
    // Had the pong been taken to arrive when the client got to it, the
    // way to the host would seem that much longer, and the frame half of
    // that younger.
    let expected = on_the_way + 2 * decoding;
    let summary = client.finished().unwrap();
    let latency = summary.latency.expect("no latency was measured");
    assert!(latency + 100 * MS >= expected, "measured {latency:?}");
    assert!(latency < expected + SLACK, "measured {latency:?}");
}

/// The whole milliseconds a caption gives for the stage called `name`.
fn stage(caption: &str, name: &str) -> u64 {
    let after = caption.split(&format!("{name} ")).nth(1);
    after
        .and_then(|rest| rest.split(|letter: char| !letter.is_ascii_digit()).next())
        .and_then(|digits| digits.parse().ok())
        .unwrap_or_else(|| panic!("`{caption}` does not say what `{name}` took"))
}

#[test]
fn whoever_asks_is_told_how_the_stream_goes_and_how_late_its_pictures_are() {
    let (host, client) = loopback::pair(ROOMY);
    let told = Arc::new(Mutex::new(Vec::new()));
    let hears = Arc::clone(&told);
    let client = in_background(move || {
        let renderer = Box::new(RecordingRenderer::default());
        ClientPipeline::new(client, vec![Box::new(RawDecoder)], renderer)
            .telling(move |going, latency| hears.lock().unwrap().push((going, latency)))
            .run(&StopSignal::new())
    });
    let mut host = Host::greeting(host);
    host.answer_a_ping_after(Duration::ZERO);

    for _ in 0..13 {
        host.send_a_frame(200 * MS, 100 * MS);
        thread::sleep(100 * MS);
    }
    host.close();

    client.finished().unwrap();
    let told = told.lock().unwrap();
    let (going, latency) = told.first().expect("nobody was told");
    assert_eq!(going.expect("there is a stream").by, By::Address);
    let latency = latency.expect("it is known");
    assert!(
        (200 * MS..200 * MS + SLACK).contains(&latency),
        "{latency:?}"
    );
}

#[test]
fn a_report_says_in_which_stage_the_time_went() {
    let decoding = 60 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let captions = Arc::clone(&renderer.captions);
    let client = in_background(move || {
        let decoder = Box::new(SlowDecoder(decoding));
        ClientPipeline::new(client, vec![decoder], Box::new(renderer)).run(&StopSignal::new())
    });
    let mut host = Host::greeting(host);
    // A round trip of 80 ms, which the client takes to be 40 ms each way.
    // The answer was in fact on its way back for no time at all.
    host.answer_a_ping_after(80 * MS);

    // Frames that spent 100 ms with their host and as long on the way,
    // for longer than a client measures before it reports. The way from
    // the host is taken to be 40 ms at its fastest, and the frames to have
    // waited for all the 100 ms they took beyond the answer.
    for _ in 0..13 {
        host.send_a_frame(200 * MS, 100 * MS);
        thread::sleep(100 * MS);
    }
    host.close();

    client.finished().unwrap();
    let captions = captions.lock().unwrap();
    let caption = captions.first().expect("the stream was never reported on");
    let slack = u64::try_from(SLACK.as_millis()).unwrap();
    assert_eq!(stage(caption, "host"), 100, "`{caption}`");
    assert!(
        (40..40 + slack).contains(&stage(caption, "path")),
        "`{caption}`"
    );
    assert!(
        (99..100 + slack).contains(&stage(caption, "queue")),
        "`{caption}`"
    );
    assert!(
        (60..60 + slack).contains(&stage(caption, "decode")),
        "`{caption}`"
    );
    assert!(stage(caption, "show") < 60, "`{caption}`");
    // The renderer does not say when a frame reached the screen.
    assert!(!caption.contains("screen"), "`{caption}`");
}

#[test]
fn a_pong_that_answers_no_ping_ends_the_session() {
    let (client, mut host) = client_and_its_host();
    let asked = host.answer_a_ping();

    // The same answer again: the ping it answered is no longer open.
    let again = host.pong_after(asked, Duration::ZERO);
    send(&mut host.connection, &again);

    let error = client.finished().unwrap_err();
    assert!(
        matches!(error, SessionError::UnexpectedMessage("pong")),
        "the client ended with {error:?}"
    );
}

#[test]
fn a_pong_stamped_with_another_time_than_the_ping_ends_the_session() {
    let (client, mut host) = client_and_its_host();
    let Some(Message::Ping { asked }) = next_message_or_ping(&mut host.connection) else {
        panic!("the client said something other than a ping");
    };

    let another = host.pong_after(asked + MS, Duration::ZERO);
    send(&mut host.connection, &another);

    let error = client.finished().unwrap_err();
    assert!(
        matches!(error, SessionError::UnexpectedMessage("pong")),
        "the client ended with {error:?}"
    );
}

#[test]
fn a_ping_from_a_host_ends_the_session() {
    let (client, mut host) = client_and_its_host();

    let asked = Duration::ZERO;
    send(&mut host.connection, &Message::Ping { asked });

    let error = client.finished().unwrap_err();
    assert!(
        matches!(error, SessionError::UnexpectedMessage("ping")),
        "the client ended with {error:?}"
    );
}

/// The video messages among the next `count` that `client` receives.
fn frames_among(client: &mut Connection, count: usize) -> Vec<VideoPacket> {
    let messages = (0..count).filter_map(|_| next_message(client));
    messages
        .filter_map(|message| match message {
            Message::Video(packet) => Some(packet),
            _ => None,
        })
        .collect()
}

#[test]
fn a_host_answers_a_ping_with_the_clock_it_stamps_its_frames_with() {
    let (host, mut client) = loopback::pair(ROOMY);
    // A source without an end: the client leaving ends this stream.
    let host = start_host(synthetic_host(host, None));
    greet(&mut client);
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));
    let before = frames_among(&mut client, 3);

    let asked = Duration::from_micros(123_456);
    send(&mut client, &Message::Ping { asked });
    let deadline = Instant::now() + PATIENCE;
    let (heard, answered, after) = loop {
        assert!(Instant::now() < deadline, "the host never answered");
        match next_message(&mut client) {
            Some(Message::Pong {
                asked: echoed,
                heard,
                answered,
            }) => {
                assert_eq!(echoed, asked);
                break (heard, answered, frames_among(&mut client, 3));
            }
            Some(Message::Video(_)) => {}
            other => panic!("the host said {other:?}"),
        }
    };
    client.sender.close().unwrap();

    host.finished().unwrap();
    // A frame is handed to the transport after it was captured, and the
    // clock read what it did between the frames around the answer.
    for packet in before.iter().chain(&after) {
        assert!(packet.sent >= packet.frame.pts, "{packet:?}");
    }
    let (sent_before, sent_after) = (before[2].sent, after[0].sent);
    assert!(sent_before <= answered, "{sent_before:?}, {answered:?}");
    assert!(answered <= sent_after, "{answered:?}, {sent_after:?}");
    assert!(sent_after < sent_before + SLACK);
    // The ping left after the third frame was read, and was heard before
    // it was answered.
    assert!(sent_before <= heard, "{sent_before:?}, {heard:?}");
    assert!(heard <= answered, "{heard:?}, {answered:?}");
}

/// A source that has nothing to give until its test lets it look again, and
/// that ends when its test lets go of it.
struct Gated {
    epoch: Instant,
    look_again: mpsc::Receiver<()>,
}

impl Capturer for Gated {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, _timeout: Duration) -> Result<Captured, CaptureError> {
        match self.look_again.recv_timeout(PATIENCE) {
            Ok(()) => Ok(Captured::TimedOut),
            Err(_) => Ok(Captured::Ended),
        }
    }
}

#[test]
fn a_pong_says_how_long_its_host_took_to_get_to_the_ping() {
    let held = 150 * MS;
    let (host, mut client) = loopback::pair(ROOMY);
    let (look_again, gate) = mpsc::channel();
    let capturer = Gated {
        epoch: Instant::now(),
        look_again: gate,
    };
    let encoders: Vec<Box<dyn Encoder>> = vec![Box::new(RawEncoder)];
    let host = start_host(HostPipeline::new(Box::new(capturer), encoders, host));
    greet(&mut client);
    assert!(matches!(
        next_message(&mut client),
        Some(Message::Hello { .. })
    ));

    // The host waits for its source, and hears nobody meanwhile.
    let asked = Duration::ZERO;
    send(&mut client, &Message::Ping { asked });
    thread::sleep(held);
    look_again.send(()).unwrap();
    let pong = next_message(&mut client);
    drop(look_again);

    host.finished().unwrap();
    let Some(Message::Pong {
        heard, answered, ..
    }) = pong
    else {
        panic!("the host said {pong:?}");
    };
    assert!(answered >= heard + held, "{heard:?}, {answered:?}");
    assert!(answered < heard + held + SLACK, "{heard:?}, {answered:?}");
}

/// An encoder that takes its time over every frame.
struct SlowEncoder(Duration);

impl Encoder for SlowEncoder {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn request_keyframe(&mut self) {}

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        thread::sleep(self.0);
        RawEncoder.encode(frame)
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

/// The first video message a host sends to a client that only greets it.
fn first_frame_of(host: HostPipeline, mut client: Connection) -> VideoPacket {
    let host = start_host(host);
    greet(&mut client);
    let frame = loop {
        match next_message(&mut client) {
            Some(Message::Video(packet)) => break packet,
            Some(Message::Hello { .. }) => {}
            other => panic!("the host said {other:?}"),
        }
    };
    client.sender.close().unwrap();
    host.finished().unwrap();
    frame
}

#[test]
fn a_frame_is_stamped_as_sent_when_it_leaves_the_encoder() {
    let encoding = 60 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let capturer = Box::new(synthetic_capturer(None));
    let encoders: Vec<Box<dyn Encoder>> = vec![Box::new(SlowEncoder(encoding))];

    let frame = first_frame_of(HostPipeline::new(capturer, encoders, host), client);

    let with_its_host = frame.sent.saturating_sub(frame.frame.pts);
    assert!(with_its_host >= encoding, "{with_its_host:?}");
    assert!(with_its_host < encoding + SLACK, "{with_its_host:?}");
}

#[test]
fn a_host_reads_its_clock_from_the_epoch_of_its_source() {
    let earlier = 120 * MS;
    let (host, client) = loopback::pair(ROOMY);
    let capturer = synthetic_capturer(None);
    // The time of the source starts here, well before its stream does: its
    // first frame is already that old when the host takes it.
    let epoch = capturer.epoch();
    thread::sleep(earlier);

    let host = synthetic_host_with(capturer, host);
    let frame = first_frame_of(host, client);

    assert_eq!(frame.frame.pts, Duration::ZERO);
    assert!(frame.sent >= earlier, "sent at {:?}", frame.sent);
    assert!(frame.sent <= epoch.elapsed());
}

fn synthetic_host_with(capturer: impl Capturer + 'static, connection: Connection) -> HostPipeline {
    let encoders: Vec<Box<dyn Encoder>> = vec![Box::new(RawEncoder)];
    HostPipeline::new(Box::new(capturer), encoders, connection)
}

#[test]
fn two_pipelines_measure_the_latency_of_their_stream() {
    let (host, client) = loopback::pair(ROOMY);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let captions = Arc::clone(&renderer.captions);
    // A source without an end: the test ends the stream.
    let host = start_host(synthetic_host(host, None));
    let stop = StopSignal::new();
    let client = start_stoppable_client(client, renderer, &stop);

    // The first report comes a second into the stream.
    assert!(
        eventually(|| !captions.lock().unwrap().is_empty()),
        "the stream was never reported on"
    );
    stop.request();

    let summary = client.finished().unwrap();
    host.finished().unwrap();
    let latency = summary.latency.expect("no latency was measured");
    assert!(latency < SLACK, "measured {latency:?}");
    assert!(!presented.lock().unwrap().is_empty());
    let caption = captions.lock().unwrap()[0].clone();
    assert!(caption.contains(" fps "), "the caption was `{caption}`");
    assert!(
        caption.contains(" ms (host "),
        "the caption was `{caption}`"
    );
}
