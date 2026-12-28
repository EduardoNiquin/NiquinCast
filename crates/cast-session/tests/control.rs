//! A client that controls its host: the pointer, from the window of one to
//! the desktop of the other.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_frame::{Codec, Frame, Place, Size};
use cast_input::backend::synthetic::SyntheticInjector;
use cast_input::{Injector, InputError, Point};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientPipeline, HostPipeline, HostSummary, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, Received};

use crate::common::{Background, PATIENCE, eventually, in_background, next_message};

/// Room for all that a test says without waiting for an answer.
const ROOMY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// The display that is shown: the right one of two.
const SCREEN: Region = Region {
    x: 1_080,
    y: 0,
    size: Size::new(2_560, 1_440),
};

/// A screen that stands still, and that answers as late as its test wants.
struct StillScreen {
    region: Option<Region>,
    epoch: Instant,
    /// Let go of when the source may answer again, if it is held up.
    held_up: Option<mpsc::Receiver<()>>,
    waits_left: u32,
}

impl StillScreen {
    fn showing(region: Option<Region>) -> Self {
        Self {
            region,
            epoch: Instant::now(),
            held_up: None,
            waits_left: 100_000,
        }
    }
}

impl Capturer for StillScreen {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn region(&self) -> Option<Region> {
        self.region
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.waits_left = self
            .waits_left
            .checked_sub(1)
            .expect("the host went on asking a source that has nothing");
        match self.held_up.take() {
            // It ends when the test lets go of the other end.
            Some(held_up) => drop(held_up.recv_timeout(PATIENCE)),
            None => std::thread::sleep(timeout),
        }
        Ok(Captured::TimedOut)
    }
}

/// A desktop that takes its pointer back after some moves.
struct TakenBack {
    moves_left: u32,
    asked: Arc<AtomicU32>,
}

impl Injector for TakenBack {
    fn move_pointer(&mut self, _place: Point) -> Result<(), InputError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        match self.moves_left.checked_sub(1) {
            Some(left) => {
                self.moves_left = left;
                Ok(())
            }
            None => Err(InputError::Ended),
        }
    }
}

type RunningHost = Background<Result<HostSummary, SessionError>>;

/// A host of `screen` that lets the client the test plays control it
/// through `injector`, if there is one. They have greeted each other.
fn host_of(
    screen: StillScreen,
    injector: Option<Box<dyn Injector>>,
    stop: &StopSignal,
) -> (RunningHost, Connection) {
    let (host, mut client) = loopback::pair(ROOMY);
    let stop = stop.clone();
    let host = in_background(move || {
        let encoders: Vec<Box<dyn cast_codec::Encoder>> = vec![Box::new(RawEncoder)];
        let mut pipeline = HostPipeline::new(Box::new(screen), encoders, host);
        if let Some(injector) = injector {
            pipeline = pipeline.controlled_through(injector);
        }
        pipeline.run(&stop)
    });
    say(&mut client, &greeting());
    let greeted = next_message(&mut client);
    assert!(matches!(greeted, Some(Message::Hello { .. })));
    (host, client)
}

fn greeting() -> Message {
    Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
    }
}

fn say(peer: &mut Connection, message: &Message) {
    peer.sender
        .send(Delivery::Reliable, message.encode())
        .unwrap();
}

/// The place a client points at that sees pixel `x`, `y` of the screen.
fn seen_at(x: f64, y: f64) -> Place {
    Place::at(x, y, SCREEN.size).unwrap()
}

/// The pixel of the desktop that `point` lies in.
fn pixel(point: Point) -> (f32, f32) {
    (point.x.floor(), point.y.floor())
}

#[test]
fn a_client_that_may_moves_the_pointer_over_the_display_it_sees() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);

    let told = next_message(&mut client);
    for (x, y) in [(0.0, 0.0), (100.0, 200.0), (2_559.0, 1_439.0)] {
        say(&mut client, &Message::Pointer(seen_at(x, y)));
    }
    let moved = eventually(|| desktop.places().len() == 3);
    stop.request();
    host.finished().unwrap();

    assert_eq!(told, Some(Message::Control { allowed: true }));
    assert!(moved, "moved to {:?}", desktop.places());
    let places: Vec<_> = desktop.places().into_iter().map(pixel).collect();
    assert_eq!(
        places,
        [(1_080.0, 0.0), (1_180.0, 200.0), (3_639.0, 1_439.0)]
    );
}

#[test]
fn the_pointer_moves_while_the_host_waits_for_its_screen() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let (let_go, held_up) = mpsc::channel();
    let screen = StillScreen {
        held_up: Some(held_up),
        ..StillScreen::showing(Some(SCREEN))
    };
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);

    say(&mut client, &Message::Pointer(seen_at(5.0, 5.0)));
    let started = Instant::now();
    let moved = eventually(|| !desktop.places().is_empty());
    let took = started.elapsed();
    drop(let_go);
    stop.request();
    host.finished().unwrap();

    assert!(moved && took < PATIENCE / 2, "the pointer took {took:?}");
}

#[test]
fn a_client_that_may_not_control_its_host_is_turned_away_when_it_points() {
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, None, &stop);

    say(&mut client, &Message::Pointer(seen_at(5.0, 5.0)));

    let ended = host.finished();
    assert!(
        matches!(ended, Err(SessionError::UnexpectedMessage("pointer"))),
        "got {ended:?}"
    );
}

#[test]
fn a_source_that_shows_no_part_of_the_desktop_is_not_controlled() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen::showing(None);
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);

    // Whatever the host has to say of control, it says before this.
    say(
        &mut client,
        &Message::Ping {
            asked: Duration::ZERO,
        },
    );
    let told = next_message(&mut client);
    stop.request();
    host.finished().unwrap();

    assert!(matches!(told, Some(Message::Pong { .. })), "got {told:?}");
}

#[test]
fn a_desktop_that_takes_its_pointer_back_ends_the_control_and_not_the_stream() {
    let asked = Arc::new(AtomicU32::new(0));
    let desktop = TakenBack {
        moves_left: 1,
        asked: Arc::clone(&asked),
    };
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, Some(Box::new(desktop)), &stop);

    let mut told = vec![next_message(&mut client)];
    // The client goes on pointing: it has not heard yet.
    for x in 0..4_u8 {
        say(&mut client, &Message::Pointer(seen_at(x.into(), 0.0)));
    }
    say(
        &mut client,
        &Message::Ping {
            asked: Duration::ZERO,
        },
    );
    told.push(next_message(&mut client));
    let answered = next_message(&mut client);
    stop.request();
    host.finished().unwrap();

    let control = |allowed| Some(Message::Control { allowed });
    assert_eq!(told, [control(true), control(false)]);
    assert!(
        matches!(answered, Some(Message::Pong { .. })),
        "got {answered:?}"
    );
    // Once it has refused, it is not asked again.
    assert_eq!(asked.load(Ordering::Relaxed), 2);
}

/// A window over which the pointer of its user goes where the test says,
/// a place each time the window is asked.
struct PointedAt {
    places: mpsc::Receiver<Place>,
    /// Whether the window was told that it controls the host, each time.
    controls: Arc<Mutex<Vec<bool>>>,
}

impl Renderer for PointedAt {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn pointer(&mut self) -> Option<Place> {
        self.places.try_recv().ok()
    }

    fn controls_host(&mut self, controls: bool) {
        self.controls.lock().unwrap().push(controls);
    }
}

/// A client whose user points where the test says, and what is on the other
/// side of its connection.
struct Pointing {
    points: mpsc::Sender<Place>,
    controls: Arc<Mutex<Vec<bool>>>,
    run: Background<Result<cast_session::ClientSummary, SessionError>>,
}

impl Pointing {
    fn over(connection: Connection) -> Self {
        let (points, places) = mpsc::channel();
        let controls = Arc::default();
        let window = PointedAt {
            places,
            controls: Arc::clone(&controls),
        };
        let run = in_background(move || {
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
                .run(&StopSignal::new())
        });
        Self {
            points,
            controls,
            run,
        }
    }

    /// Waits until the window was told `controls` last.
    fn was_told_that_it_controls(&self, controls: bool) -> bool {
        eventually(|| self.controls.lock().unwrap().last() == Some(&controls))
    }
}

#[test]
fn a_client_says_where_its_user_points_only_while_its_host_lets_it() {
    let (mut host, client) = loopback::pair(ROOMY);
    let client = Pointing::over(client);
    let place = |x: u16| Place { x, y: 7 };

    say(&mut host, &greeting());
    let greeted = next_message(&mut host);
    // The window has been asked for this one by the time it is told to
    // hide the pointer: it is asked every few milliseconds.
    client.points.send(place(1)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    say(&mut host, &Message::Control { allowed: true });
    let hid = client.was_told_that_it_controls(true);
    client.points.send(place(2)).unwrap();
    let pointed = next_message(&mut host);
    say(&mut host, &Message::Control { allowed: false });
    let showed = client.was_told_that_it_controls(false);
    client.points.send(place(3)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    host.sender.close().unwrap();
    client.run.finished().unwrap();
    let mut afterwards = Vec::new();
    while let Ok(Received::Message(bytes, _)) = host.receiver.recv(Duration::ZERO) {
        afterwards.push(Message::decode(bytes).unwrap());
    }
    afterwards.retain(|message| !matches!(message, Message::Ping { .. }));

    assert!(matches!(greeted, Some(Message::Hello { .. })));
    assert!(hid && showed);
    assert_eq!(pointed, Some(Message::Pointer(place(2))));
    assert_eq!(afterwards, []);
}

#[test]
fn the_pointer_of_the_host_follows_that_of_the_client_to_the_pixel() {
    let desktop = SyntheticInjector::default();
    let (host, client) = loopback::pair(ROOMY);
    let stop = StopSignal::new();
    let host = {
        let (desktop, stop) = (desktop.clone(), stop.clone());
        in_background(move || {
            let screen = StillScreen::showing(Some(SCREEN));
            HostPipeline::new(Box::new(screen), vec![Box::new(RawEncoder)], host)
                .controlled_through(Box::new(desktop))
                .run(&stop)
        })
    };
    let client = Pointing::over(client);
    let controls = client.was_told_that_it_controls(true);

    // A window of half the size of the display it shows.
    let window = Size::new(1_280, 720);
    let mut followed = Vec::new();
    for (x, y, expected) in [
        (0.0, 0.0, (1_080.0, 0.0)),
        (321.0, 123.0, (1_722.0, 246.0)),
        (1_279.0, 719.0, (3_638.0, 1_438.0)),
    ] {
        client
            .points
            .send(Place::at(x, y, window).unwrap())
            .unwrap();
        followed.push(eventually(|| {
            desktop.places().last().copied().map(pixel) == Some(expected)
        }));
    }
    stop.request();
    host.finished().unwrap();
    client.run.finished().unwrap();

    assert!(controls);
    assert_eq!(followed, [true; 3], "went to {:?}", desktop.places());
}
