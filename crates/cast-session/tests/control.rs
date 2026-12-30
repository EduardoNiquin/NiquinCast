//! A client that controls its host: the pointer, its buttons, the wheel and
//! the keyboard, from the window of one to the desktop of the other.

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
use cast_frame::{Button, Codec, Frame, Input, Key, Place, Size, Switch, Wheel};
use cast_input::backend::synthetic::SyntheticInjector;
use cast_input::{Action, Injector, InputError, Point};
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
    /// What it shows, which its test may change. A clone is the same.
    region: Arc<Mutex<Option<Region>>>,
    epoch: Instant,
    /// Let go of when the source may answer again, if it is held up.
    held_up: Option<mpsc::Receiver<()>>,
    waits_left: u32,
    /// Where the display after the one that is shown lies, if there is one.
    next: Option<Region>,
}

impl StillScreen {
    fn showing(region: Option<Region>) -> Self {
        Self {
            region: Arc::new(Mutex::new(region)),
            epoch: Instant::now(),
            held_up: None,
            waits_left: 100_000,
            next: None,
        }
    }
}

impl Capturer for StillScreen {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn region(&self) -> Option<Region> {
        *self.region.lock().unwrap()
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

    fn show_next_display(&mut self) {
        let mut region = self.region.lock().unwrap();
        *region = std::mem::replace(&mut self.next, *region);
    }
}

/// A desktop that takes its pointer and keyboard back after some actions.
struct TakenBack {
    actions_left: u32,
    asked: Arc<AtomicU32>,
}

impl Injector for TakenBack {
    fn inject(&mut self, _action: Action) -> Result<bool, InputError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        match self.actions_left.checked_sub(1) {
            Some(left) => {
                self.actions_left = left;
                Ok(true)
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
        window: None,
    }
}

fn say(peer: &mut Connection, message: &Message) {
    peer.sender
        .send(Delivery::Reliable, message.encode())
        .unwrap();
}

const LEFT: Switch = Switch::Button(Button::Left);
const SHIFT: Switch = Switch::Key(Key(0xE1));

/// Says that the user of `client` did `input`.
fn does(client: &mut Connection, input: Input) {
    say(client, &Message::Input(input));
}

/// The place a client points at that sees pixel `x`, `y` of the screen.
fn seen_at(x: f64, y: f64) -> Place {
    Place::at(x, y, SCREEN.size).unwrap()
}

/// The pixels of the desktop that its pointer was moved to.
fn places(desktop: &SyntheticInjector) -> Vec<(f32, f32)> {
    let actions = desktop.actions().into_iter();
    actions
        .filter_map(|action| match action {
            Action::MoveTo(Point { x, y }) => Some((x.floor(), y.floor())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_client_that_may_moves_the_pointer_over_the_display_it_sees() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);

    let told = next_message(&mut client);
    for (x, y) in [(0.0, 0.0), (100.0, 200.0), (2_559.0, 1_439.0)] {
        say(&mut client, &Message::Input(Input::Pointer(seen_at(x, y))));
    }
    let moved = eventually(|| places(&desktop).len() == 3);
    stop.request();
    host.finished().unwrap();

    assert_eq!(told, Some(Message::Control { allowed: true }));
    assert!(moved, "moved to {:?}", places(&desktop));
    assert_eq!(
        places(&desktop),
        [(1_080.0, 0.0), (1_180.0, 200.0), (3_639.0, 1_439.0)]
    );
}

#[test]
fn the_pointer_follows_a_display_that_changes_its_size_and_place() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let region = Arc::clone(&screen.region);
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);
    let middle = seen_at(1_280.0, 720.0);

    does(&mut client, Input::Pointer(middle));
    let before = eventually(|| places(&desktop) == [(2_360.0, 720.0)]);
    *region.lock().unwrap() = Some(Region {
        x: -1_920,
        y: 100,
        size: Size::new(1_920, 1_080),
    });
    // The host learns of it by itself, a little later.
    let after = eventually(|| {
        does(&mut client, Input::Pointer(middle));
        std::thread::sleep(Duration::from_millis(10));
        places(&desktop).last() == Some(&(-960.0, 640.0))
    });
    stop.request();
    host.finished().unwrap();

    assert!(before && after, "moved to {:?}", places(&desktop));
}

#[test]
fn a_client_that_controls_its_host_goes_to_the_next_display_and_its_pointer_with_it() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen {
        next: Some(Region {
            x: 0,
            y: 0,
            size: Size::new(1_080, 1_920),
        }),
        ..StillScreen::showing(Some(SCREEN))
    };
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);
    let middle = seen_at(1_280.0, 720.0);

    does(&mut client, Input::NextDisplay);
    // The host learns by itself where that one lies, a little later.
    let is_on_it = eventually(|| {
        does(&mut client, Input::Pointer(middle));
        std::thread::sleep(Duration::from_millis(10));
        places(&desktop).last() == Some(&(540.0, 960.0))
    });
    stop.request();
    host.finished().unwrap();

    assert!(is_on_it, "moved to {:?}", places(&desktop));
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

    say(
        &mut client,
        &Message::Input(Input::Pointer(seen_at(5.0, 5.0))),
    );
    let started = Instant::now();
    let moved = eventually(|| !places(&desktop).is_empty());
    let took = started.elapsed();
    drop(let_go);
    stop.request();
    host.finished().unwrap();

    assert!(moved && took < PATIENCE / 2, "the pointer took {took:?}");
}

#[test]
fn a_client_that_may_not_control_its_host_is_turned_away_whatever_it_does() {
    for (input, named) in [
        (Input::Pointer(seen_at(5.0, 5.0)), "pointer"),
        (Input::Down(LEFT), "button"),
        (Input::Up(SHIFT), "key"),
        (Input::Wheel(Wheel { right: 0, down: 1 }), "wheel"),
        (Input::LetGo, "let go"),
        (Input::NextDisplay, "next display"),
    ] {
        let stop = StopSignal::new();
        let screen = StillScreen::showing(Some(SCREEN));
        let (host, mut client) = host_of(screen, None, &stop);

        does(&mut client, input);

        let ended = host.finished();
        assert!(
            matches!(ended, Err(SessionError::UnexpectedMessage(what)) if what == named),
            "got {ended:?}"
        );
    }
}

/// How a stream ends while the client holds something down.
#[derive(Debug, Clone, Copy)]
enum End {
    /// The client closes the connection.
    Leaves,
    /// It vanishes, and the connection is lost.
    Vanishes,
    /// It says what it may not.
    Misbehaves,
    /// The host is stopped.
    Stops,
}

#[test]
fn however_the_stream_ends_nothing_stays_down_on_the_host() {
    for end in [End::Leaves, End::Vanishes, End::Misbehaves, End::Stops] {
        let desktop = SyntheticInjector::default();
        let stop = StopSignal::new();
        let screen = StillScreen::showing(Some(SCREEN));
        let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);

        does(&mut client, Input::Down(SHIFT));
        does(&mut client, Input::Down(LEFT));
        let pressed = eventually(|| desktop.actions().len() == 2);
        match end {
            End::Leaves => client.sender.close().unwrap(),
            End::Vanishes => drop(client),
            End::Misbehaves => say(&mut client, &greeting()),
            End::Stops => stop.request(),
        }
        // How it ended is for other tests.
        let _ = host.finished();

        assert!(pressed, "{end:?}");
        let expected = [
            Action::Press(SHIFT),
            Action::Press(LEFT),
            Action::Release(LEFT),
            Action::Release(SHIFT),
        ];
        assert_eq!(desktop.actions(), expected, "{end:?}");
    }
}

#[test]
fn what_a_client_holds_down_comes_up_once_it_is_silent_and_the_stream_goes_on() {
    let desktop = SyntheticInjector::default();
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, Some(Box::new(desktop.clone())), &stop);
    let ping = Message::Ping {
        asked: Duration::ZERO,
    };

    does(&mut client, Input::Down(SHIFT));
    // One that goes on asking for the time holds on to it.
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(500));
        say(&mut client, &ping);
    }
    let held = desktop.actions();
    let let_go = eventually(|| desktop.actions().len() == 2);
    // It is back, and lets go of what is up already.
    does(&mut client, Input::Up(SHIFT));
    does(&mut client, Input::Down(LEFT));
    does(&mut client, Input::Up(LEFT));
    let goes_on = eventually(|| desktop.actions().len() == 4);
    stop.request();
    host.finished().unwrap();

    assert_eq!(held, [Action::Press(SHIFT)]);
    assert!(let_go && goes_on);
    let expected = [
        Action::Press(SHIFT),
        Action::Release(SHIFT),
        Action::Press(LEFT),
        Action::Release(LEFT),
    ];
    assert_eq!(desktop.actions(), expected);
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
        actions_left: 1,
        asked: Arc::clone(&asked),
    };
    let stop = StopSignal::new();
    let screen = StillScreen::showing(Some(SCREEN));
    let (host, mut client) = host_of(screen, Some(Box::new(desktop)), &stop);

    let mut told = vec![next_message(&mut client)];
    // The client goes on pointing: it has not heard yet.
    for x in 0..4_u8 {
        say(
            &mut client,
            &Message::Input(Input::Pointer(seen_at(x.into(), 0.0))),
        );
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

/// A window in which its user does what the test says.
struct PlayedWindow {
    done: mpsc::Receiver<Input>,
    /// Set once the test does no more: the user closes the window.
    closed: bool,
    /// Whether the window was told that it controls the host, each time.
    controls: Arc<Mutex<Vec<bool>>>,
}

impl Renderer for PlayedWindow {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(if self.closed {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn input(&mut self) -> Option<Input> {
        let done = self.done.try_recv();
        self.closed = done == Err(mpsc::TryRecvError::Disconnected);
        done.ok()
    }

    fn controls_host(&mut self, controls: bool) {
        self.controls.lock().unwrap().push(controls);
    }
}

/// A client whose user does what the test says.
struct Controlling {
    /// Dropped, it closes the window.
    does: mpsc::Sender<Input>,
    controls: Arc<Mutex<Vec<bool>>>,
    run: Background<Result<cast_session::ClientSummary, SessionError>>,
}

impl Controlling {
    fn over(connection: Connection) -> Self {
        let (does, done) = mpsc::channel();
        let controls = Arc::default();
        let window = PlayedWindow {
            done,
            closed: false,
            controls: Arc::clone(&controls),
        };
        let run = in_background(move || {
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
                .run(&StopSignal::new())
        });
        Self {
            does,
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
    let client = Controlling::over(client);
    let place = |x: u16| Place { x, y: 7 };

    say(&mut host, &greeting());
    let greeted = next_message(&mut host);
    // The window has been asked for this one by the time it is told to
    // hide the pointer: it is asked every few milliseconds.
    client.does.send(Input::Pointer(place(1))).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    say(&mut host, &Message::Control { allowed: true });
    let hid = client.was_told_that_it_controls(true);
    client.does.send(Input::Pointer(place(2))).unwrap();
    let pointed = next_message(&mut host);
    say(&mut host, &Message::Control { allowed: false });
    let showed = client.was_told_that_it_controls(false);
    client.does.send(Input::Pointer(place(3))).unwrap();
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
    assert_eq!(pointed, Some(Message::Input(Input::Pointer(place(2)))));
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
    let client = Controlling::over(client);
    let controls = client.was_told_that_it_controls(true);

    // A window of half the size of the display it shows.
    let window = Size::new(1_280, 720);
    let mut followed = Vec::new();
    for (x, y, expected) in [
        (0.0, 0.0, (1_080.0, 0.0)),
        (321.0, 123.0, (1_722.0, 246.0)),
        (1_279.0, 719.0, (3_638.0, 1_438.0)),
    ] {
        let place = Place::at(x, y, window).unwrap();
        client.does.send(Input::Pointer(place)).unwrap();
        followed.push(eventually(|| places(&desktop).last() == Some(&expected)));
    }
    stop.request();
    host.finished().unwrap();
    client.run.finished().unwrap();

    assert!(controls);
    assert_eq!(followed, [true; 3], "went to {:?}", places(&desktop));
}

#[test]
fn what_the_user_does_at_the_client_is_done_on_the_host_in_order() {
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
    let client = Controlling::over(client);
    let controls = client.was_told_that_it_controls(true);
    let letter = Switch::Key(Key(0x04));
    let wheel = Wheel {
        right: 0,
        down: -Wheel::NOTCH,
    };

    // A drag, a turn of the wheel, a capital letter, and the window loses
    // the focus with a key down. All at once, as a hand never does.
    for input in [
        Input::Pointer(seen_at(100.0, 100.0)),
        Input::Down(LEFT),
        Input::Pointer(seen_at(200.0, 100.0)),
        Input::Up(LEFT),
        Input::Wheel(wheel),
        Input::Down(SHIFT),
        Input::Down(letter),
        Input::Up(letter),
        Input::LetGo,
    ] {
        client.does.send(input).unwrap();
    }
    let all = eventually(|| desktop.actions().last() == Some(&Action::Release(SHIFT)));
    stop.request();
    host.finished().unwrap();
    client.run.finished().unwrap();

    assert!(controls && all, "did {:?}", desktop.actions());
    assert_eq!(places(&desktop), [(1_180.0, 100.0), (1_280.0, 100.0)]);
    let mut done = desktop.actions();
    let moves = [done.remove(2), done.remove(0)];
    assert!(moves.iter().all(|done| matches!(done, Action::MoveTo(_))));
    let expected = [
        Action::Press(LEFT),
        Action::Release(LEFT),
        Action::Scroll(wheel),
        Action::Press(SHIFT),
        Action::Press(letter),
        Action::Release(letter),
        Action::Release(SHIFT),
    ];
    assert_eq!(done, expected);
}

#[test]
fn a_chord_that_closes_the_window_leaves_none_of_its_keys_down_on_the_host() {
    let desktop = SyntheticInjector::default();
    let (host, client) = loopback::pair(ROOMY);
    let host = {
        let desktop = desktop.clone();
        in_background(move || {
            let screen = StillScreen::showing(Some(SCREEN));
            HostPipeline::new(Box::new(screen), vec![Box::new(RawEncoder)], host)
                .controlled_through(Box::new(desktop))
                .run(&StopSignal::new())
        })
    };
    let client = Controlling::over(client);
    let controls = client.was_told_that_it_controls(true);
    // Control, alt and shift; the key that closes stays with the client.
    let chord = [0xE0, 0xE1, 0xE2].map(|usage| Switch::Key(Key(usage)));

    for key in chord {
        client.does.send(Input::Down(key)).unwrap();
    }
    let pressed = eventually(|| desktop.actions().len() == 3);
    drop(client.does);
    client.run.finished().unwrap();
    host.finished().unwrap();

    assert!(controls && pressed);
    let expected = [chord.map(Action::Press), chord.map(Action::Release)];
    assert_eq!(desktop.actions(), expected.as_flattened());
}
