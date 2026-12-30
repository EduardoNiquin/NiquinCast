//! A client whose connection is lost, and that gets another one to its host.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_codec::backend::raw::RawDecoder;
use cast_codec::{CodecError, Decoder};
use cast_core::trouble::Trouble;
use cast_frame::{Codec, EncodedFrame, Frame, Size};
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_render::Renderer;
use cast_session::{ClientPipeline, ClientSummary, NoConnection, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, HangUp, MessageSender, PromptSender, TransportError};
use cast_words::Language;

use crate::common::window::{Event, Watched};
use crate::common::{
    Background, Noting, PATIENCE, eventually, in_background, next_message, video_frame,
    video_message,
};

const ROOMY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// Time for a client to do what it must not.
const SETTLE: Duration = Duration::from_millis(800);

/// What the window says while the connection is made again.
fn again() -> Event {
    Event::Notice(Language::English.words().stream.again.to_owned())
}

type Attempt = Result<Connection, NoConnection>;

/// The way back of a client: each attempt takes what its test has given, or
/// waits for it.
struct Way {
    gives: mpsc::Sender<Attempt>,
    attempts: Arc<AtomicUsize>,
}

impl Way {
    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    /// Has the next attempt fail because `error`.
    fn fails(&self, error: TransportError) {
        self.gives.send(Err(error.into())).unwrap();
    }

    /// Has the next attempt lead to a host, which is returned.
    fn leads_to_a_host(&self) -> Connection {
        let (host, connection) = loopback::pair(ROOMY);
        self.gives.send(Ok(connection)).unwrap();
        host
    }
}

/// A client that has `decoders` and shows its stream on `renderer`, the host it
/// is connected to at first, and its way back.
fn client_with(
    decoders: Vec<Box<dyn Decoder>>,
    renderer: impl Renderer + Send + 'static,
) -> (
    Background<Result<ClientSummary, SessionError>>,
    Connection,
    Way,
) {
    let (host, connection) = loopback::pair(ROOMY);
    let (gives, outcomes) = mpsc::channel();
    let attempts = Arc::<AtomicUsize>::default();
    let outcomes = Mutex::new(outcomes);
    let way = {
        let attempts = Arc::clone(&attempts);
        move || {
            attempts.fetch_add(1, Ordering::SeqCst);
            let attempt = outcomes.lock().unwrap().recv_timeout(PATIENCE);
            attempt.unwrap_or_else(|_| Err(nobody_there().into()))
        }
    };
    let client = in_background(move || {
        ClientPipeline::new(connection, decoders, Box::new(renderer))
            .coming_back_by(way)
            .run(&StopSignal::new())
    });
    (client, host, Way { gives, attempts })
}

fn client_on(
    watched: &Watched,
) -> (
    Background<Result<ClientSummary, SessionError>>,
    Connection,
    Way,
) {
    client_with(vec![Box::new(RawDecoder)], watched.window())
}

fn nobody_there() -> TransportError {
    TransportError::Connect("nobody there".to_owned())
}

fn say(host: &mut Connection, message: &Message) {
    let sender = &mut host.sender;
    sender.send(Delivery::Reliable, message.encode()).unwrap();
}

/// Greets the client at the other end of `host`, which sends `codecs`, and
/// returns those that the client shows.
fn greet_with(host: &mut Connection, codecs: &[Codec]) -> Vec<Codec> {
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: codecs.to_vec(),
        window: None,
    };
    say(host, &hello);
    match next_message(host) {
        Some(Message::Hello { codecs, .. }) => codecs,
        other => panic!("the client said {other:?} for a greeting"),
    }
}

/// Greets the client at the other end of `host` and shows it a picture.
fn stream_to(host: &mut Connection) {
    greet_with(host, &[Codec::Raw]);
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, video_message(0)).unwrap();
}

/// Waits for `count` pictures to have been shown on `watched`.
fn has_shown(watched: &Watched, count: usize) -> bool {
    eventually(|| {
        let events = watched.events();
        events
            .iter()
            .filter(|event| **event == Event::Presented)
            .count()
            == count
    })
}

#[test]
fn a_client_whose_connection_is_lost_goes_on_over_another_one_in_the_same_window() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    greet_with(&mut host, &[Codec::Raw]);
    say(&mut host, &Message::Control { allowed: true });
    assert!(eventually(|| watched.events() == [Event::Controls(true)]));
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, video_message(0)).unwrap();
    assert!(has_shown(&watched, 1));

    drop(host);
    let mut host = way.leads_to_a_host();
    greet_with(&mut host, &[Codec::Raw]);
    say(&mut host, &Message::Control { allowed: true });
    assert!(eventually(
        || watched.events().last() == Some(&Event::Controls(true))
    ));
    // Numbered from the first again, as the stream of any host is.
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, video_message(0)).unwrap();
    assert!(has_shown(&watched, 2));
    host.sender.close().unwrap();

    let summary = client.finished().unwrap();
    assert_eq!((summary.frames_presented, summary.frames_lost), (2, 0));
    assert_eq!(way.attempts(), 1);
    assert_eq!(
        watched.events(),
        [
            Event::Controls(true),
            Event::Presented,
            // Its user has their pointer back meanwhile.
            Event::Controls(false),
            again(),
            Event::Controls(true),
            Event::Presented,
            Event::Gone
        ]
    );
}

#[test]
fn a_client_tries_again_until_its_host_is_back() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);
    assert!(has_shown(&watched, 1));

    drop(host);
    way.fails(nobody_there());
    // One that is gone again before it has greeted was no stream.
    drop(way.leads_to_a_host());
    let mut host = way.leads_to_a_host();
    stream_to(&mut host);
    assert!(has_shown(&watched, 2));
    host.sender.close().unwrap();

    client.finished().unwrap();
    assert_eq!(way.attempts(), 3);
}

#[test]
fn a_client_that_was_forgotten_meanwhile_is_told_so_and_does_not_come_back() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);

    drop(host);
    let mut host = way.leads_to_a_host();
    greet_with(&mut host, &[Codec::Raw]);
    say(&mut host, &Message::Refused(Refusal::Unpaired));

    let why = (Language::English.words().trouble)(Trouble::Unpaired);
    assert!(eventually(|| watched
        .notices()
        .last()
        .is_some_and(|said| said == why)));
    std::thread::sleep(SETTLE);
    assert_eq!(way.attempts(), 1);
    watched.closed.store(true, Ordering::Relaxed);
    let ended = client.finished();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Unpaired))),
        "{ended:?}"
    );
}

#[test]
fn a_client_that_may_do_something_else_from_now_on_comes_back_for_it_and_says_so() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);
    assert!(has_shown(&watched, 1));

    say(&mut host, &Message::Refused(Refusal::RightsChanged));
    let mut host = way.leads_to_a_host();
    greet_with(&mut host, &[Codec::Raw]);
    say(&mut host, &Message::Control { allowed: true });
    assert!(eventually(
        || watched.events().last() == Some(&Event::Controls(true))
    ));
    host.sender.close().unwrap();

    client.finished().unwrap();
    // Not that the connection was lost, which it was not.
    let why = (Language::English.words().trouble)(Trouble::RightsChanged);
    assert_eq!(watched.notices(), [why]);
}

#[test]
fn whoever_asks_how_the_stream_goes_is_told_that_there_is_none_until_it_is_back() {
    let watched = Watched::default();
    let told = Arc::<Mutex<Vec<bool>>>::default();
    let (mut host, connection) = loopback::pair(ROOMY);
    let (gives, outcomes) = mpsc::channel::<Attempt>();
    let outcomes = Mutex::new(outcomes);
    let client = in_background({
        let (window, told) = (Box::new(watched.window()), Arc::clone(&told));
        move || {
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], window)
                .telling(move |going, _| told.lock().unwrap().push(going.is_some()))
                .coming_back_by(move || outcomes.lock().unwrap().recv_timeout(PATIENCE).unwrap())
                .run(&StopSignal::new())
        }
    });
    let last_told = |is_there: bool| eventually(|| told.lock().unwrap().last() == Some(&is_there));

    stream_to(&mut host);
    assert!(last_told(true));
    drop(host);
    assert!(last_told(false));
    // Nothing else is said for as long as it lasts.
    thread::sleep(2 * SETTLE);
    assert!(last_told(false) && !told.lock().unwrap().is_empty());
    let (mut host, connection) = loopback::pair(ROOMY);
    gives.send(Ok(connection)).unwrap();
    stream_to(&mut host);
    assert!(last_told(true));
    host.sender.close().unwrap();

    client.finished().unwrap();
    let mut told = told.lock().unwrap().clone();
    told.dedup();
    assert_eq!(told, [true, false, true]);
}

#[test]
fn a_client_that_is_back_says_that_it_is_the_same_window() {
    let hears_from = |host: &mut Connection| {
        say(
            host,
            &Message::Hello {
                version: PROTOCOL_VERSION,
                codecs: vec![Codec::Raw],
                window: None,
            },
        );
        match next_message(host) {
            Some(Message::Hello {
                window: Some(window),
                ..
            }) => window,
            other => panic!("the client said {other:?} for a greeting"),
        }
    };
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);

    let first = hears_from(&mut host);
    drop(host);
    let mut host = way.leads_to_a_host();
    let back = hears_from(&mut host);
    host.sender.close().unwrap();
    client.finished().unwrap();

    assert_eq!(back.number, first.number);
    // It lost the first connection between the two.
    assert!(back.age > first.age, "{back:?} after {first:?}");
    // Another window is another one.
    let (client, mut host, _way) = client_on(&Watched::default());
    assert_ne!(hears_from(&mut host).number, first.number);
    host.sender.close().unwrap();
    client.finished().unwrap();
}

#[test]
fn a_client_that_its_host_or_its_user_parts_with_does_not_come_back() {
    for refusal in [Refusal::Busy, Refusal::Replaced, Refusal::Unpaired] {
        let watched = Watched::default();
        let (client, mut host, way) = client_on(&watched);
        stream_to(&mut host);

        say(&mut host, &Message::Refused(refusal));

        assert!(eventually(|| !watched.notices().is_empty()));
        watched.closed.store(true, Ordering::Relaxed);
        client.finished().unwrap_err();
        assert_eq!(way.attempts(), 0, "after {refusal:?}");
    }

    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);
    host.sender.close().unwrap();
    client.finished().unwrap();
    assert_eq!(way.attempts(), 0, "after its host closed");

    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);
    assert!(has_shown(&watched, 1));
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap();
    assert_eq!(way.attempts(), 0, "after its user closed the window");
}

#[test]
fn a_host_that_never_greeted_is_not_connected_to_again() {
    let watched = Watched::default();
    let (client, host, way) = client_on(&watched);

    drop(host);

    let why = (Language::English.words().trouble)(Trouble::Lost);
    assert!(eventually(|| watched.notices() == [why]));
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap_err();
    assert_eq!(way.attempts(), 0);
}

#[test]
fn a_host_that_greets_and_goes_is_not_connected_to_at_once_each_time() {
    let watched = Watched::default();
    let attempts = Arc::<AtomicUsize>::default();
    // Each connection is to a host that has greeted already, and is gone.
    let greets_and_goes = || {
        let (mut host, connection) = loopback::pair(ROOMY);
        let codecs = vec![Codec::Raw];
        let version = PROTOCOL_VERSION;
        say(
            &mut host,
            &Message::Hello {
                version,
                codecs,
                window: None,
            },
        );
        thread::spawn(move || {
            // The client says its greeting first.
            next_message(&mut host);
        });
        connection
    };
    let connection = greets_and_goes();
    let client = in_background({
        let (window, attempts) = (watched.window(), Arc::clone(&attempts));
        move || {
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
                .coming_back_by(move || {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    Ok(greets_and_goes())
                })
                .run(&StopSignal::new())
        }
    });

    assert!(eventually(|| attempts.load(Ordering::SeqCst) > 0));
    thread::sleep(2 * SETTLE);
    watched.closed.store(true, Ordering::Relaxed);

    client.finished().unwrap();
    // Half a second, one, and two between them.
    let made = attempts.load(Ordering::SeqCst);
    assert!(made <= 3, "{made} attempts");
}

#[test]
fn a_user_who_closes_the_window_does_not_wait_for_an_attempt_to_end() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);

    drop(host);
    // It goes on until its test gives it something.
    assert!(eventually(|| way.attempts() == 1));
    let closed = Instant::now();
    watched.closed.store(true, Ordering::Relaxed);

    // They closed it, which is no failure.
    client.finished().unwrap();
    assert!(closed.elapsed() < PATIENCE / 2);
    assert!(watched.is_gone());
}

/// A sender that waits for its peer to take what it closes with, until it is
/// hung up on.
struct NeverHeard {
    inner: Box<dyn MessageSender>,
    hung_up: Arc<AtomicBool>,
}

struct Hangs(Arc<AtomicBool>);

impl HangUp for Hangs {
    fn hang_up(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl MessageSender for NeverHeard {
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
        self.inner.was_interrupted()
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        self.inner.prompt()
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(Hangs(Arc::clone(&self.hung_up)))
    }

    fn close(&mut self) -> Result<(), TransportError> {
        eventually(|| self.hung_up.load(Ordering::SeqCst));
        Err(TransportError::Lost("timed out".to_owned()))
    }
}

#[test]
fn a_user_who_closes_the_window_does_not_wait_for_a_host_that_does_not_answer() {
    let watched = Watched::default();
    let hung_up = Arc::<AtomicBool>::default();
    let (mut host, mut connection) = loopback::pair(ROOMY);
    connection.sender = Box::new(NeverHeard {
        inner: connection.sender,
        hung_up: Arc::clone(&hung_up),
    });
    let window = watched.window();
    let client = in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
            .run(&StopSignal::new())
    });
    stream_to(&mut host);
    assert!(has_shown(&watched, 1));

    let closed = Instant::now();
    watched.closed.store(true, Ordering::Relaxed);

    // They closed it, which is no failure.
    client.finished().unwrap();
    assert!(hung_up.load(Ordering::SeqCst));
    assert!(closed.elapsed() < PATIENCE / 2);
}

#[test]
fn a_client_that_meets_another_host_at_the_address_says_so_and_stops() {
    let watched = Watched::default();
    let (client, mut host, way) = client_on(&watched);
    stream_to(&mut host);

    drop(host);
    way.fails(TransportError::AnotherHost {
        proved: [1; 32].into(),
        expected: [2; 32].into(),
    });

    let why = (Language::English.words().trouble)(Trouble::AnotherComputer);
    assert!(eventually(|| watched
        .notices()
        .last()
        .is_some_and(|said| said == why)));
    watched.closed.store(true, Ordering::Relaxed);
    let ended = client.finished().unwrap_err();
    assert_eq!(Trouble::from(&ended), Trouble::AnotherComputer);
    assert_eq!(way.attempts(), 1);
}

/// A decoder of HEVC that takes nothing of it, as that of a card which has
/// given up.
struct GivenUp;

impl Decoder for GivenUp {
    fn codec(&self) -> Codec {
        Codec::Hevc
    }

    fn decode(&mut self, _frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        Err(CodecError::MalformedBitstream("not for this card"))
    }
}

/// Sends a keyframe of `codec` to the client at the other end of `host`.
fn show_in(host: &mut Connection, codec: Codec) {
    let (frame, _) = video_frame(codec, 0, true, Duration::ZERO, Instant::now());
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, frame).unwrap();
}

#[test]
fn a_client_whose_decoder_gives_up_on_a_codec_asks_its_host_for_another() {
    let watched = Watched::default();
    let decoded = Arc::default();
    let other = Noting {
        codec: Codec::H264,
        decoded: Arc::clone(&decoded),
    };
    let decoders: Vec<Box<dyn Decoder>> =
        vec![Box::new(GivenUp), Box::new(other), Box::new(RawDecoder)];
    let (client, mut host, way) = client_with(decoders, watched.window());
    let sends = [Codec::Hevc, Codec::H264, Codec::Raw];
    assert_eq!(greet_with(&mut host, &sends), sends);
    say(&mut host, &Message::Control { allowed: true });
    assert!(eventually(|| watched.events() == [Event::Controls(true)]));

    show_in(&mut host, Codec::Hevc);
    // It leaves in order: receiving would fail otherwise.
    while next_message(&mut host).is_some() {}
    let mut host = way.leads_to_a_host();
    assert_eq!(greet_with(&mut host, &sends), [Codec::H264, Codec::Raw]);
    show_in(&mut host, Codec::H264);
    assert!(has_shown(&watched, 1));
    host.sender.close().unwrap();

    client.finished().unwrap();
    assert_eq!(decoded.lock().unwrap().len(), 1);
    // Nothing was wrong with the connection, and it takes a moment. What the
    // user holds is told to the next stream from the start.
    let events = [
        Event::Controls(true),
        Event::Controls(false),
        Event::Presented,
        Event::Gone,
    ];
    assert_eq!(watched.events(), events);
}

#[test]
fn a_client_that_shares_no_other_video_codec_ends_with_the_one_it_has() {
    let other = Noting {
        codec: Codec::H264,
        decoded: Arc::default(),
    };
    let alone: Vec<Box<dyn Decoder>> = vec![Box::new(GivenUp), Box::new(RawDecoder)];
    let with_another: Vec<Box<dyn Decoder>> =
        vec![Box::new(GivenUp), Box::new(other), Box::new(RawDecoder)];
    // Uncompressed pixels are no way out, whichever side lacks the other.
    for (decoders, sends) in [
        (alone, [Codec::Hevc, Codec::H264, Codec::Raw].as_slice()),
        (with_another, &[Codec::Hevc, Codec::Raw]),
    ] {
        let watched = Watched::default();
        let (client, mut host, way) = client_with(decoders, watched.window());
        greet_with(&mut host, sends);

        show_in(&mut host, Codec::Hevc);

        assert!(eventually(|| !watched.notices().is_empty()));
        watched.closed.store(true, Ordering::Relaxed);
        let ended = client.finished();
        assert!(matches!(ended, Err(SessionError::Codec(_))), "{ended:?}");
        assert_eq!(way.attempts(), 0);
    }
}

/// A decoder that is a frame late: it gives the picture before.
#[derive(Default)]
struct FrameLate(Option<Frame>);

impl Decoder for FrameLate {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn begin_anew(&mut self) {
        self.0 = None;
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        let picture = Frame::from_yuv420(Size::new(2, 2), vec![0; 6], frame.pts)?;
        Ok(self.0.replace(picture))
    }
}

#[test]
fn a_client_that_is_back_shows_no_picture_of_the_stream_before() {
    let watched = Watched::default();
    let (client, mut host, way) =
        client_with(vec![Box::new(FrameLate::default())], watched.window());
    greet_with(&mut host, &[Codec::H264]);
    show_in(&mut host, Codec::H264);
    let (second, _) = video_frame(Codec::H264, 1, false, Duration::ZERO, Instant::now());
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, second).unwrap();
    // The first one, and the decoder still has the second.
    assert!(has_shown(&watched, 1));

    drop(host);
    assert!(eventually(|| watched.events().contains(&again())));
    let shown = watched.events();
    let mut host = way.leads_to_a_host();
    greet_with(&mut host, &[Codec::H264]);
    show_in(&mut host, Codec::H264);
    host.sender.close().unwrap();

    // The notice stays until there is a picture of this stream.
    client.finished().unwrap();
    assert_eq!(watched.events(), [&shown[..], &[Event::Gone]].concat());
}
