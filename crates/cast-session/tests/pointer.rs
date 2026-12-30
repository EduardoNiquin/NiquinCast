//! The pointer of a host that is no part of its picture: from its desktop
//! to the window of its client, beside the frames.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cast_capture::backend::synthetic::{POINTER_KEEPS_ITS_LOOK, test_pointer};
use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Codec, Frame, Input, PixelFormat, Place, PointerNews, PointerShape, Size};
use cast_input::backend::synthetic::SyntheticInjector;
use cast_input::{Action, Injector, InputError};
use cast_proto::{HostPointer, Message, PROTOCOL_VERSION};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{
    ClientPipeline, ClientSummary, HostPipeline, HostSummary, SessionError, StopSignal,
};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, Received};

use crate::common::{
    Background, PATIENCE, SIZE, eventually, in_background, next_message, start_host,
    synthetic_capturer,
};

/// Room for all that a test says without waiting for an answer.
const ROOMY: NonZeroUsize = NonZeroUsize::new(1_024).unwrap();

/// The display that is shown.
const SCREEN: Region = Region {
    x: 0,
    y: 0,
    size: Size::new(1_920, 1_080),
};

/// Longer than a picture stands before it is sent again, several times over.
const QUIET: Duration = Duration::from_millis(400);

/// A screen that captures what its test says, and stands still until then.
struct PlayedScreen {
    epoch: Instant,
    played: mpsc::Receiver<Captured>,
}

impl Capturer for PlayedScreen {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn region(&self) -> Option<Region> {
        Some(SCREEN)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        Ok(match self.played.recv_timeout(timeout) {
            Ok(captured) => captured,
            Err(mpsc::RecvTimeoutError::Timeout) => Captured::TimedOut,
            Err(mpsc::RecvTimeoutError::Disconnected) => Captured::Ended,
        })
    }
}

/// A host whose screen and client are played by a test.
struct PlayedHost {
    /// Dropped, it ends the stream.
    screen: mpsc::Sender<Captured>,
    client: Connection,
    run: Background<Result<HostSummary, SessionError>>,
}

impl PlayedHost {
    /// A host whose client may control it through `desktop`, if there is
    /// one. They have greeted each other.
    fn controlled_through(desktop: Option<Box<dyn Injector>>) -> Self {
        let (host, mut client) = loopback::pair(ROOMY);
        let (screen, played) = mpsc::channel();
        let run = in_background(move || {
            let epoch = Instant::now();
            let screen = PlayedScreen { epoch, played };
            let mut host = HostPipeline::new(Box::new(screen), vec![Box::new(RawEncoder)], host);
            if let Some(desktop) = desktop {
                host = host.controlled_through(desktop);
            }
            host.run(&StopSignal::new())
        });
        say(&mut client, &greeting());
        let greeted = next_message(&mut client);
        assert!(matches!(greeted, Some(Message::Hello { .. })));
        Self {
            screen,
            client,
            run,
        }
    }

    fn points(&self, news: PointerNews) {
        self.screen.send(Captured::Pointer(news)).unwrap();
    }

    /// The next thing the client is told of the pointer, which must be the
    /// next it is told at all.
    fn told(&mut self) -> HostPointer {
        match next_message(&mut self.client) {
            Some(Message::HostPointer(told)) => told,
            other => panic!("the client was told {other:?} instead"),
        }
    }

    /// Everything the client is told until it is told nothing for a while.
    fn told_until_quiet(&mut self) -> Vec<Message> {
        let mut told = Vec::new();
        while let Received::Message(bytes, _) = self.client.receiver.recv(QUIET).unwrap() {
            told.push(Message::decode(bytes).unwrap());
        }
        told
    }

    fn ends(self) -> HostSummary {
        drop(self.screen);
        self.run.finished().unwrap()
    }
}

fn greeting() -> Message {
    Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    }
}

fn say(peer: &mut Connection, message: &Message) {
    peer.sender
        .send(Delivery::Reliable, message.encode())
        .unwrap();
}

/// A place of the screen, in its pixels.
fn at(x: f64, y: f64) -> Place {
    Place::at(x, y, SCREEN.size).unwrap()
}

/// A shape that can be told from others by `shade`.
fn shape(shade: u8) -> PointerShape {
    PointerShape::new(Size::new(1, 1), (0, 0), vec![shade, 0, 0, 255]).unwrap()
}

fn a_frame() -> Captured {
    let pixels = vec![0; 16];
    let size = Size::new(2, 2);
    let frame = Frame::from_packed(size, PixelFormat::Bgra8, pixels, Duration::ZERO);
    Captured::Frame(frame.unwrap())
}

#[test]
fn a_pointer_that_moves_over_a_still_picture_costs_no_frame() {
    let mut host = PlayedHost::controlled_through(None);
    host.screen.send(a_frame()).unwrap();
    let before = host.told_until_quiet();

    let places: Vec<_> = (0..100).map(|x| at(f64::from(x), 7.0)).collect();
    for place in &places {
        host.points(PointerNews::At(*place));
    }
    let after = host.told_until_quiet();
    let summary = host.ends();

    // The picture, and once more for a decoder that is a frame late.
    assert!(
        matches!(before[..], [Message::Video(_), Message::Video(_)]),
        "got {before:?}"
    );
    let expected: Vec<_> = places
        .into_iter()
        .map(|place| Message::HostPointer(HostPointer::At(place)))
        .collect();
    assert_eq!(after, expected);
    assert_eq!((summary.frames_sent, summary.frames_repeated), (2, 1));
}

#[test]
fn a_picture_that_stands_goes_again_however_much_the_pointer_moves() {
    let mut host = PlayedHost::controlled_through(None);
    host.screen.send(a_frame()).unwrap();

    // It never rests as long as a picture has to.
    let deadline = Instant::now() + PATIENCE;
    let mut video = 0;
    for x in 0.. {
        assert!(Instant::now() < deadline, "the picture never went again");
        host.points(PointerNews::At(at(f64::from(x % 1_000), 7.0)));
        std::thread::sleep(Duration::from_millis(1));
        while let Received::Message(bytes, _) = host.client.receiver.recv(Duration::ZERO).unwrap() {
            video += u32::from(matches!(Message::decode(bytes), Ok(Message::Video(_))));
        }
        if video == 2 {
            break;
        }
    }
    host.ends();
}

#[test]
fn a_shape_crosses_the_connection_once() {
    let mut host = PlayedHost::controlled_through(None);
    let looks = |shade| PointerNews::Looks(shape(shade));

    let mut told = Vec::new();
    for news in [looks(1), looks(2), looks(1), PointerNews::Unseen, looks(2)] {
        host.points(news);
        told.push(host.told());
    }
    host.ends();

    let new = |number, shade| HostPointer::LooksNew {
        number,
        shape: shape(shade),
    };
    assert_eq!(
        told,
        [
            new(0, 1),
            new(1, 2),
            HostPointer::Looks { number: 0 },
            HostPointer::Unseen,
            HostPointer::Looks { number: 1 },
        ]
    );
}

#[test]
fn a_client_that_moves_the_pointer_is_told_only_where_something_else_does() {
    let desktop = SyntheticInjector::default();
    let mut host = PlayedHost::controlled_through(Some(Box::new(desktop.clone())));
    let control = next_message(&mut host.client);
    assert_eq!(control, Some(Message::Control { allowed: true }));
    // Asks for a place, and waits until the desktop has moved there.
    let mut asked = 0;
    let mut asks = |host: &mut PlayedHost, place| {
        asked += 1;
        say(&mut host.client, &Message::Input(Input::Pointer(place)));
        assert!(eventually(|| desktop.actions().len() == asked));
    };

    asks(&mut host, at(100.0, 100.0));
    host.points(PointerNews::At(at(100.0, 100.0)));
    // Its own way there was not told, or this would not be the first.
    host.points(PointerNews::At(at(900.0, 100.0)));
    assert_eq!(host.told(), HostPointer::At(at(900.0, 100.0)));

    asks(&mut host, at(101.0, 100.0));
    host.points(PointerNews::At(at(101.0, 100.0)));
    assert_eq!(host.told(), HostPointer::Following);

    host.points(PointerNews::Unseen);
    assert_eq!(host.told(), HostPointer::Unseen);
    host.ends();
}

#[test]
fn a_client_whose_moves_do_not_bring_the_pointer_back_is_told_that_it_is_held() {
    let desktop = SyntheticInjector::default();
    let mut host = PlayedHost::controlled_through(Some(Box::new(desktop)));
    let control = next_message(&mut host.client);
    assert_eq!(control, Some(Message::Control { allowed: true }));
    let place = at(100.0, 100.0);

    host.points(PointerNews::Unseen);
    assert_eq!(host.told(), HostPointer::Unseen);
    // Nobody moves it, so nobody knows.
    assert_eq!(host.told_until_quiet(), []);
    say(&mut host.client, &Message::Input(Input::Pointer(place)));
    assert_eq!(host.told(), HostPointer::Held);

    // Let go of where the client has asked for it, it is told all the same.
    host.points(PointerNews::Looks(shape(1)));
    assert!(matches!(host.told(), HostPointer::LooksNew { .. }));
    host.points(PointerNews::At(place));
    assert_eq!(host.told(), HostPointer::At(place));
    host.ends();
}

/// A desktop that takes its pointer back once it was moved.
struct MovedOnce {
    is_moved: bool,
}

impl Injector for MovedOnce {
    fn inject(&mut self, _action: Action) -> Result<bool, InputError> {
        if std::mem::replace(&mut self.is_moved, true) {
            return Err(InputError::Ended);
        }
        Ok(true)
    }
}

#[test]
fn a_client_that_moves_the_pointer_no_more_is_told_where_it_left_it() {
    let desktop = MovedOnce { is_moved: false };
    let mut host = PlayedHost::controlled_through(Some(Box::new(desktop)));
    let control = next_message(&mut host.client);
    assert_eq!(control, Some(Message::Control { allowed: true }));
    let (own, next) = (at(100.0, 100.0), at(100.0, 200.0));

    say(&mut host.client, &Message::Input(Input::Pointer(own)));
    // Answered once the desktop has moved there.
    let asked = Duration::ZERO;
    say(&mut host.client, &Message::Ping { asked });
    let answer = next_message(&mut host.client);
    assert!(matches!(answer, Some(Message::Pong { .. })));
    host.points(PointerNews::At(own));
    // It is heard of after the place, which was told to nobody.
    host.points(PointerNews::Unseen);
    assert_eq!(host.told(), HostPointer::Unseen);
    say(&mut host.client, &Message::Input(Input::Pointer(own)));

    let ended = next_message(&mut host.client);
    assert_eq!(ended, Some(Message::Control { allowed: false }));
    assert_eq!(host.told(), HostPointer::At(own));
    host.points(PointerNews::At(next));
    assert_eq!(host.told(), HostPointer::At(next));
    host.ends();
}

/// A window that keeps what it is told of the pointer of the host.
#[derive(Default)]
struct ToldWindow {
    told: Arc<Mutex<Vec<PointerNews>>>,
}

impl Renderer for ToldWindow {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn host_pointer(&mut self, news: PointerNews) {
        self.told.lock().unwrap().push(news);
    }
}

type Told = Arc<Mutex<Vec<PointerNews>>>;
type RunningClient = Background<Result<ClientSummary, SessionError>>;

/// A client on `connection`, and what its window is told of the pointer.
fn client_on(connection: Connection) -> (RunningClient, Told) {
    let window = ToldWindow::default();
    let told = Arc::clone(&window.told);
    let run = in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
            .run(&StopSignal::new())
    });
    (run, told)
}

#[test]
fn a_window_is_told_what_its_host_says_of_the_pointer() {
    let (mut host, client) = loopback::pair(ROOMY);
    let (client, told) = client_on(client);
    say(&mut host, &greeting());

    let shape = shape(9);
    for (said, expected) in [
        (
            HostPointer::LooksNew {
                number: 3,
                shape: shape.clone(),
            },
            PointerNews::Looks(shape.clone()),
        ),
        (HostPointer::At(at(5.0, 5.0)), PointerNews::At(at(5.0, 5.0))),
        (HostPointer::Following, PointerNews::Following),
        (HostPointer::Held, PointerNews::Held),
        (HostPointer::Unseen, PointerNews::Unseen),
        (
            HostPointer::Looks { number: 3 },
            PointerNews::Looks(shape.clone()),
        ),
    ] {
        say(&mut host, &Message::HostPointer(said));
        assert!(
            eventually(|| told.lock().unwrap().last() == Some(&expected)),
            "the window was not told {expected:?}"
        );
    }
    host.sender.close().unwrap();
    client.finished().unwrap();

    assert_eq!(told.lock().unwrap().len(), 6);
}

#[test]
fn a_host_that_names_a_shape_it_never_sent_ends_the_stream() {
    let (mut host, client) = loopback::pair(ROOMY);
    let (client, _told) = client_on(client);
    say(&mut host, &greeting());

    say(
        &mut host,
        &Message::HostPointer(HostPointer::Looks { number: 3 }),
    );

    let failure = client.finished().unwrap_err();
    assert!(
        matches!(failure, SessionError::UnexpectedMessage("pointer look")),
        "got {failure:?}"
    );
}

#[test]
fn a_client_that_tells_its_host_of_a_pointer_ends_the_stream() {
    let mut host = PlayedHost::controlled_through(None);

    say(
        &mut host.client,
        &Message::HostPointer(HostPointer::Following),
    );

    let failure = host.run.finished().unwrap_err();
    assert!(
        matches!(
            failure,
            SessionError::UnexpectedMessage("pointer following")
        ),
        "got {failure:?}"
    );
}

/// The whole way: the played pointer of a test pattern, as a window sees it.
#[test]
fn the_pointer_of_a_test_pattern_reaches_the_window_beside_all_of_its_frames() {
    let frames = 2 * POINTER_KEEPS_ITS_LOOK + 10;
    let (host, client) = loopback::pair(ROOMY);
    let capturer = synthetic_capturer(Some(frames)).with_pointer();
    let host = HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], host);

    let (client, told) = client_on(client);
    let sent = start_host(host).finished().unwrap();
    let shown = client.finished().unwrap();

    assert_eq!(sent.frames_sent + sent.frames_skipped, frames);
    assert_eq!(shown.frames_lost, 0);
    // The newest is what a window is told, so some of it may be left out;
    // the rest is in order, and nothing the pointer did not do. How it looks
    // may overtake where it was.
    let told = told.lock().unwrap();
    let is_place = |news: &PointerNews| matches!(news, PointerNews::At(_));
    for places in [false, true] {
        let mut played = (0..frames).flat_map(|index| test_pointer(SIZE, index));
        let told: Vec<_> = told
            .iter()
            .filter(|news| is_place(news) == places)
            .collect();
        assert!(!told.is_empty(), "the window was told nothing");
        for news in told {
            assert!(
                played.any(|played| played == *news),
                "the window was told {news:?} out of turn"
            );
        }
    }
}
