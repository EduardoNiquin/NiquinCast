//! A program of the host that holds the pointer, as games do, and one that
//! hides it until it is moved: from the hand of the user to the program,
//! and back.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::RawEncoder;
use cast_frame::{Button, Frame, Input, Motion, Place, PointerNews, PointerShape, Size, Switch};
use cast_input::{Action, Injector, InputError, Point};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientSummary, HostPipeline, HostSummary, SessionError, StopSignal};
use cast_transport::backend::loopback;

use crate::common::{Background, eventually, in_background, start_client};

const SCREEN: Region = Region {
    x: 0,
    y: 0,
    size: Size::new(1_920, 1_080),
};

const LEFT: Switch = Switch::Button(Button::Left);

/// The program that has the pointer of a [`Machine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    /// It shows the pointer.
    Editor,
    /// It hides the pointer until it is moved.
    Film,
    /// It hides the pointer, and has the desktop keep it where it is.
    Game,
}

/// A machine whose desktop does with the pointer what `KWin` does.
#[derive(Clone)]
struct Machine(Arc<Mutex<Desktop>>);

struct Desktop {
    program: Program,
    is_seen: bool,
    pointer: (f32, f32),
    /// How far the game was told that the mouse was moved.
    turned: (i64, i64),
    /// What was pressed and let go of.
    clicks: Vec<Action>,
    news: VecDeque<PointerNews>,
    is_over: bool,
}

impl Machine {
    fn with_the_pointer_at(x: f32, y: f32) -> Self {
        let mut desktop = Desktop {
            program: Program::Editor,
            is_seen: false,
            pointer: (x, y),
            turned: (0, 0),
            clicks: Vec::new(),
            news: VecDeque::new(),
            is_over: false,
        };
        desktop.show();
        Self(Arc::new(Mutex::new(desktop)))
    }

    fn desktop(&self) -> MutexGuard<'_, Desktop> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn runs(&self, program: Program) {
        let mut desktop = self.desktop();
        desktop.program = program;
        if program == Program::Editor {
            desktop.show();
        } else {
            desktop.is_seen = false;
            desktop.news.push_back(PointerNews::Unseen);
        }
    }
}

impl Desktop {
    fn moves_to(&mut self, x: f32, y: f32) {
        self.pointer = (x.clamp(0.0, 1_919.0), y.clamp(0.0, 1_079.0));
        self.show();
    }

    fn show(&mut self) {
        if !std::mem::replace(&mut self.is_seen, true) {
            let shape = PointerShape::new(Size::new(1, 1), (0, 0), vec![255; 4]);
            self.news.push_back(PointerNews::Looks(shape.unwrap()));
        }
        let (x, y) = self.pointer;
        let place = Place::at(x.floor().into(), y.floor().into(), SCREEN.size);
        self.news.push_back(PointerNews::At(place.unwrap()));
    }
}

impl Capturer for Machine {
    fn epoch(&self) -> Instant {
        Instant::now()
    }

    fn region(&self) -> Option<Region> {
        Some(SCREEN)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut desktop = self.desktop();
            if desktop.is_over {
                return Ok(Captured::Ended);
            }
            if let Some(news) = desktop.news.pop_front() {
                return Ok(Captured::Pointer(news));
            }
            drop(desktop);
            if Instant::now() >= deadline {
                return Ok(Captured::TimedOut);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Injector for Machine {
    fn inject(&mut self, action: Action) -> Result<bool, InputError> {
        let mut desktop = self.desktop();
        let is_game = desktop.program == Program::Game;
        match action {
            Action::MoveTo(_) if is_game => {}
            Action::MoveTo(Point { x, y }) => desktop.moves_to(x, y),
            Action::MoveBy(Motion { right, down }) if is_game => {
                desktop.turned.0 += i64::from(right);
                desktop.turned.1 += i64::from(down);
            }
            Action::MoveBy(motion) => {
                let (x, y) = desktop.pointer;
                let pixels = |parts: i32| f32::from(i16::try_from(parts / 256).unwrap());
                desktop.moves_to(x + pixels(motion.right), y + pixels(motion.down));
            }
            click => desktop.clicks.push(click),
        }
        Ok(true)
    }
}

/// A window with a hand over it, which does as the one on a screen: it holds
/// the mouse for a program that holds the pointer, and tells places of the
/// picture otherwise.
#[derive(Clone)]
struct Window(Arc<Mutex<Hand>>);

#[derive(Default)]
struct Hand {
    controls: bool,
    is_held: bool,
    /// Where its pointer is, in pixels of the screen it sees.
    pointer: (i32, i32),
    /// How far it moved the mouse while that was held.
    moved: (i64, i64),
    done: VecDeque<Input>,
}

impl Window {
    fn hand(&self) -> MutexGuard<'_, Hand> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn does(&self, input: Input) {
        self.hand().done.push_back(input);
    }

    /// Moves the mouse by so many counts.
    fn moves(&self, right: i32, down: i32) {
        let mut hand = self.hand();
        let input = if hand.is_held {
            hand.moved.0 += i64::from(right) * 256;
            hand.moved.1 += i64::from(down) * 256;
            Input::Motion(Motion {
                right: right * 256,
                down: down * 256,
            })
        } else {
            let (x, y) = hand.pointer;
            hand.pointer = ((x + right).clamp(0, 1_919), (y + down).clamp(0, 1_079));
            let (x, y) = hand.pointer;
            Input::Pointer(Place::at(x.into(), y.into(), SCREEN.size).unwrap())
        };
        hand.done.push_back(input);
    }

    fn is_held(&self) -> bool {
        self.hand().is_held
    }
}

impl Renderer for Window {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }

    fn input(&mut self) -> Option<Input> {
        self.hand().done.pop_front()
    }

    fn controls_host(&mut self, controls: bool) {
        self.hand().controls = controls;
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "a place on a screen has few pixels"
    )]
    fn host_pointer(&mut self, news: PointerNews) {
        let mut hand = self.hand();
        match news {
            PointerNews::Held => hand.is_held = true,
            PointerNews::At(place) if std::mem::take(&mut hand.is_held) => {
                let (x, y) = place.within(SCREEN.size);
                hand.pointer = (x as i32, y as i32);
            }
            _ => {}
        }
    }
}

/// A user who controls a machine.
struct Played {
    machine: Machine,
    window: Window,
    host: Background<Result<HostSummary, SessionError>>,
    client: Background<Result<ClientSummary, SessionError>>,
}

impl Played {
    fn with_the_pointer_at(x: i16, y: i16) -> Self {
        let machine = Machine::with_the_pointer_at(x.into(), y.into());
        let window = Window(Arc::new(Mutex::new(Hand {
            pointer: (x.into(), y.into()),
            ..Hand::default()
        })));
        let (host, client) = loopback::pair(NonZeroUsize::new(1_024).unwrap());
        let host = in_background({
            let machine = machine.clone();
            move || {
                let (screen, desktop) = (Box::new(machine.clone()), Box::new(machine));
                HostPipeline::new(screen, vec![Box::new(RawEncoder)], host)
                    .controlled_through(desktop)
                    .run(&StopSignal::new())
            }
        });
        let client = start_client(client, window.clone());
        assert!(eventually(|| window.hand().controls));
        Self {
            machine,
            window,
            host,
            client,
        }
    }

    /// Whether the pointer of the machine is where the hand has its own.
    fn is_followed(&self) -> bool {
        let desktop = self.machine.desktop();
        let (x, y) = desktop.pointer;
        let (hand_x, hand_y) = self.window.hand().pointer;
        let near = |at: f32, hand: i32| (f64::from(at) - f64::from(hand)).abs() <= 1.0;
        desktop.is_seen && near(x, hand_x) && near(y, hand_y)
    }

    fn ends(self) {
        self.machine.desktop().is_over = true;
        self.host.finished().unwrap();
        self.client.finished().unwrap();
    }
}

#[test]
fn a_game_is_turned_without_end_and_the_pointer_is_back_in_the_hand_after_it() {
    let played = Played::with_the_pointer_at(100, 100);
    let (machine, window) = (&played.machine, &played.window);
    window.moves(5, 5);
    assert!(eventually(|| played.is_followed()));

    // A button goes down before the game holds the pointer, and comes up
    // while it does.
    window.does(Input::Down(LEFT));
    machine.runs(Program::Game);
    let held = eventually(|| {
        window.moves(1, 0);
        window.is_held()
    });
    assert!(held, "the window was not told");
    // Ten times as far as the screen is wide, and back a little.
    for _ in 0..500 {
        window.moves(40, -3);
    }
    window.does(Input::Up(LEFT));
    window.moves(-7, 0);
    let moved = window.hand().moved;
    let turned = eventually(|| machine.desktop().turned == moved);
    assert!(turned, "{:?} of {moved:?}", machine.desktop().turned);
    assert!(moved.0 > 19_000 * 256);
    assert_eq!(
        machine.desktop().clicks,
        [Action::Press(LEFT), Action::Release(LEFT)]
    );

    // It is let go of somewhere else than it was held at.
    machine.desktop().pointer = (960.0, 540.0);
    machine.runs(Program::Editor);
    assert!(eventually(|| !window.is_held()));
    assert_eq!(window.hand().pointer, (960, 540));
    window.moves(10, 0);
    assert!(eventually(|| machine.desktop().pointer.0 >= 969.0));
    assert!(played.is_followed());
    played.ends();
}

#[test]
fn a_game_that_runs_when_the_client_comes_is_turned_too() {
    let played = Played::with_the_pointer_at(100, 100);
    let (machine, window) = (&played.machine, &played.window);
    machine.runs(Program::Game);

    let turned = eventually(|| {
        window.moves(1, 1);
        machine.desktop().turned != (0, 0)
    });

    assert!(turned);
    played.ends();
}

#[test]
fn a_film_shows_the_pointer_where_the_hand_is_as_soon_as_it_moves() {
    let played = Played::with_the_pointer_at(100, 100);
    let window = &played.window;

    for _ in 0..3 {
        played.machine.runs(Program::Film);
        // The hand rests, for longer than a pointer that is moved takes to
        // be seen.
        thread::sleep(Duration::from_millis(150));
        assert!(!window.is_held(), "nobody moved");
        window.moves(30, 20);
        assert!(eventually(|| !window.is_held() && played.is_followed()));
    }
    played.ends();
}
