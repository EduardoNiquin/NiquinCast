//! The gamepads of a client, plugged into the machine of its host.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::RawEncoder;
use cast_frame::{Codec, Frame, Input, Pad, PadButton, PadButtons, PadSlot, Rumble, Size, Stick};
use cast_input::backend::synthetic::{SyntheticGamepads, SyntheticInjector};
use cast_proto::{Message, PROTOCOL_VERSION};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{HostPipeline, HostSummary, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery};

use crate::common::{Background, eventually, in_background, next_message, start_client};

/// Room for all that a test says without waiting for an answer.
const ROOMY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

const SLOT: PadSlot = PadSlot::ALL[0];

/// A display that stands still.
struct StillDisplay {
    epoch: Instant,
    waits_left: u32,
}

impl StillDisplay {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            waits_left: 100_000,
        }
    }
}

impl Capturer for StillDisplay {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn region(&self) -> Option<Region> {
        Some(Region {
            x: 0,
            y: 0,
            size: Size::new(1_920, 1_080),
        })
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

type RunningHost = Background<Result<HostSummary, SessionError>>;

/// A host at the other end of `connection`, which lets its client control it
/// and plug its gamepads into `machine`, if it has any.
fn host_with(
    connection: Connection,
    machine: Option<&SyntheticGamepads>,
    stop: &StopSignal,
) -> RunningHost {
    let machine = machine.cloned();
    let stop = stop.clone();
    in_background(move || {
        let display = Box::new(StillDisplay::new());
        let mut host = HostPipeline::new(display, vec![Box::new(RawEncoder)], connection)
            .controlled_through(Box::new(SyntheticInjector::default()));
        if let Some(machine) = machine {
            host = host.with_gamepads(Box::new(machine));
        }
        host.run(&stop)
    })
}

/// A client played by the test, which `host_with` has greeted and lets
/// control it.
fn greeted(machine: Option<&SyntheticGamepads>, stop: &StopSignal) -> (RunningHost, Connection) {
    let (host, mut client) = loopback::pair(ROOMY);
    let host = host_with(host, machine, stop);
    say(&mut client, &greeting());
    let greeted = next_message(&mut client);
    assert!(matches!(greeted, Some(Message::Hello { .. })));
    let told = next_message(&mut client);
    assert_eq!(told, Some(Message::Control { allowed: true }));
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

const PING: Message = Message::Ping {
    asked: Duration::ZERO,
};

/// A gamepad with its lowest button down and its left stick pushed.
fn held() -> Pad {
    Pad {
        buttons: PadButtons::default().with(PadButton::South, true),
        left: Stick { x: 0, y: -30_000 },
        ..Pad::default()
    }
}

/// A window whose user has a gamepad in their hands.
struct PlayedWindow {
    done: mpsc::Receiver<Input>,
    /// Set once the test does no more: the user closes the window.
    closed: bool,
    controls: mpsc::Sender<bool>,
    felt: Arc<Mutex<Vec<(PadSlot, Rumble)>>>,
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
        let _ = self.controls.send(controls);
    }

    fn rumble(&mut self, slot: PadSlot, rumble: Rumble) {
        self.felt.lock().unwrap().push((slot, rumble));
    }
}

#[test]
fn a_pad_at_the_client_is_one_on_the_host_and_rumbles_as_games_there_have_it() {
    let machine = SyntheticGamepads::default();
    let (host, client) = loopback::pair(ROOMY);
    let host = host_with(host, Some(&machine), &StopSignal::new());
    let (does, done) = mpsc::channel();
    let (controls, told) = mpsc::channel();
    let felt = Arc::default();
    let client = start_client(
        client,
        PlayedWindow {
            done,
            closed: false,
            controls,
            felt: Arc::clone(&felt),
        },
    );
    let controls = told.recv_timeout(common::PATIENCE).unwrap();

    // Plugged in, pressed and let go of at once, as no hand does.
    for pad in [Pad::default(), held(), Pad::default()] {
        does.send(Input::Pad(SLOT, Some(pad))).unwrap();
    }
    let all = eventually(|| machine.told().len() == 3);
    let rumble = Rumble {
        strong: 0xFFFF,
        weak: 3,
    };
    machine.rumble(SLOT, rumble);
    let begun = eventually(|| felt.lock().unwrap().last() == Some(&(SLOT, rumble)));
    machine.rumble(SLOT, Rumble::default());
    let ended = eventually(|| felt.lock().unwrap().last() == Some(&(SLOT, Rumble::default())));
    // The user closes the window.
    drop(does);
    client.finished().unwrap();
    host.finished().unwrap();

    assert!(controls && all, "was told {:?}", machine.told());
    assert!(begun && ended, "felt {:?}", felt.lock().unwrap());
    let expected = [
        Some(Pad::default()),
        Some(held()),
        Some(Pad::default()),
        None,
    ];
    assert_eq!(machine.told(), expected.map(|pad| (SLOT, pad)));
}

/// How a stream ends while the client holds a gamepad.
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
fn however_the_stream_ends_the_pads_are_unplugged() {
    for end in [End::Leaves, End::Vanishes, End::Misbehaves, End::Stops] {
        let machine = SyntheticGamepads::default();
        let stop = StopSignal::new();
        let (host, mut client) = greeted(Some(&machine), &stop);

        say(&mut client, &Message::Input(Input::Pad(SLOT, Some(held()))));
        let plugged = eventually(|| machine.told().len() == 1);
        match end {
            End::Leaves => client.sender.close().unwrap(),
            End::Vanishes => drop(client),
            End::Misbehaves => say(&mut client, &greeting()),
            End::Stops => stop.request(),
        }
        // How it ended is for other tests.
        let _ = host.finished();

        assert!(plugged, "{end:?}");
        let expected = [Some(held()), Some(Pad::default()), None];
        assert_eq!(machine.told(), expected.map(|pad| (SLOT, pad)), "{end:?}");
    }
}

#[test]
fn a_silent_client_has_its_pads_rest_and_not_unplugged() {
    let machine = SyntheticGamepads::default();
    let stop = StopSignal::new();
    let (host, mut client) = greeted(Some(&machine), &stop);

    say(&mut client, &Message::Input(Input::Pad(SLOT, Some(held()))));
    let rested = eventually(|| machine.told().len() == 2);
    let told = machine.told();
    stop.request();
    host.finished().unwrap();

    assert!(rested);
    let expected = [(SLOT, Some(held())), (SLOT, Some(Pad::default()))];
    assert_eq!(told, expected);
}

#[test]
fn a_client_is_reminded_of_a_rumble_that_goes_on_until_it_ends() {
    let machine = SyntheticGamepads::default();
    let stop = StopSignal::new();
    let (host, mut client) = greeted(Some(&machine), &stop);
    let rumble = Rumble { strong: 9, weak: 0 };

    machine.rumble(SLOT, rumble);
    let begun = next_message(&mut client);
    let reminded = next_message(&mut client);
    machine.rumble(SLOT, Rumble::default());
    let ended = next_message(&mut client);
    // Whatever else the host has to say, it says before it answers.
    thread::sleep(Duration::from_millis(1_200));
    say(&mut client, &PING);
    let afterwards = next_message(&mut client);
    stop.request();
    host.finished().unwrap();

    let goes_on = Some(Message::Rumble(SLOT, rumble));
    assert_eq!([begun, reminded], [goes_on.clone(), goes_on]);
    assert_eq!(ended, Some(Message::Rumble(SLOT, Rumble::default())));
    assert!(
        matches!(afterwards, Some(Message::Pong { .. })),
        "got {afterwards:?}"
    );
}

#[test]
fn a_host_that_has_no_pads_goes_on_without_them() {
    let stop = StopSignal::new();
    let (host, mut client) = greeted(None, &stop);

    say(&mut client, &Message::Input(Input::Pad(SLOT, Some(held()))));
    say(&mut client, &Message::Input(Input::Pad(SLOT, None)));
    say(&mut client, &PING);
    let answered = next_message(&mut client);
    stop.request();
    host.finished().unwrap();

    assert!(
        matches!(answered, Some(Message::Pong { .. })),
        "got {answered:?}"
    );
}

#[test]
fn a_client_that_may_not_control_its_host_plugs_nothing_into_it() {
    let machine = SyntheticGamepads::default();
    let (host, mut client) = loopback::pair(ROOMY);
    let host = {
        let machine = machine.clone();
        in_background(move || {
            let display = Box::new(StillDisplay::new());
            HostPipeline::new(display, vec![Box::new(RawEncoder)], host)
                .with_gamepads(Box::new(machine))
                .run(&StopSignal::new())
        })
    };

    say(&mut client, &greeting());
    say(&mut client, &Message::Input(Input::Pad(SLOT, Some(held()))));
    let ended = host.finished();

    assert!(
        matches!(ended, Err(SessionError::UnexpectedMessage("gamepad"))),
        "got {ended:?}"
    );
    assert_eq!(machine.told(), []);
}
