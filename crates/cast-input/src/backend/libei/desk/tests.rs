//! The connection, with a desktop played by the test at its other end.

use std::io::{Read, Write};
use std::time::Instant;

use cast_frame::{Button, Key, Motion, Wheel};
use reis::eis;
use reis::handshake::EisHandshaker;
use reis::request::{self, EisRequest, EisRequestConverter, Seat};
use rustix::time::Timespec;

use super::*;
use crate::Point;

/// What a desktop calls the same as [`WANTED`].
const ASKED: [request::DeviceCapability; 5] = [
    request::DeviceCapability::Pointer,
    request::DeviceCapability::PointerAbsolute,
    request::DeviceCapability::Button,
    request::DeviceCapability::Scroll,
    request::DeviceCapability::Keyboard,
];

/// How long the desktop of a test waits for what must come.
const DEADLINE: Timespec = Timespec {
    tv_sec: 5,
    tv_nsec: 0,
};

/// A desktop that has greeted a program and was asked for its devices.
struct PlayedDesktop {
    context: eis::Context,
    requests: EisRequestConverter,
    seat: Seat,
}

impl PlayedDesktop {
    fn asked_through(socket: UnixStream) -> Self {
        let context = eis::Context::new(socket).unwrap();
        let mut greeting = EisHandshaker::new(&context, 1);
        let greeted = loop {
            let said = next_request(&context).expect("the program left");
            if let Some(greeted) = greeting.handle_request(said).unwrap() {
                break greeted;
            }
        };
        assert_eq!(greeted.name.as_deref(), Some(NAME));
        assert_eq!(greeted.context_type, eis::handshake::ContextType::Sender);
        let requests = EisRequestConverter::new(&context, greeted, 1);
        let offered = ASKED.into_iter().chain([request::DeviceCapability::Touch]);
        let seat = requests.handle().add_seat(Some("seat"), offered.collect());
        let mut desktop = Self {
            context,
            requests,
            seat,
        };
        desktop.context.flush().unwrap();

        let Some(EisRequest::Bind(asked)) = desktop.next() else {
            panic!("the program did not ask for a device");
        };
        let mut capabilities = asked.capabilities.iter().collect::<Vec<_>>();
        capabilities.sort_by_key(|asked| ASKED.iter().position(|known| known == asked));
        assert_eq!(capabilities, ASKED);
        desktop
    }

    /// What the program does next, or `None` once it left.
    fn next(&mut self) -> Option<EisRequest> {
        loop {
            if let Some(request) = self.requests.next_request() {
                return Some(request);
            }
            self.requests
                .handle_request(next_request(&self.context)?)
                .unwrap();
        }
    }

    /// Offers a device that can do what is `capable`, and returns it once
    /// the program holds it, with the number by which it tells this use of
    /// it apart.
    fn offers(&mut self, capable: &[request::DeviceCapability]) -> (request::Device, u32) {
        let device = self.seat.add_device(
            Some("device"),
            eis::device::DeviceType::Virtual,
            capable.iter().copied().collect(),
            |device| {
                if capable.contains(&request::DeviceCapability::PointerAbsolute) {
                    device.device().region(0, 0, 2_560, 1_440, 1.0);
                }
            },
        );
        self.context.flush().unwrap();
        // A desktop of this version waits to hear it before it goes on.
        let said = self.next();
        assert!(matches!(said, Some(EisRequest::Ready(_))), "got {said:?}");
        let uses = self.accepts(&device);
        (device, uses)
    }

    /// Offers a pointer that is told where to go, with buttons and a wheel,
    /// as KDE does.
    fn offers_a_pointer(&mut self) -> request::Device {
        self.offers(&ASKED[1..4]).0
    }

    /// Offers one that is told how far to go, which KDE gives buttons and a
    /// wheel of its own.
    fn offers_a_mouse(&mut self) -> request::Device {
        self.offers(&[ASKED[0], ASKED[2], ASKED[3]]).0
    }

    /// Offers a keyboard, which KDE makes a device of its own.
    fn offers_a_keyboard(&mut self) -> request::Device {
        self.offers(&ASKED[4..]).0
    }

    /// Accepts input from `device`, and returns the number of this use.
    fn accepts(&mut self, device: &request::Device) -> u32 {
        device.resumed();
        self.context.flush().unwrap();
        match self.next() {
            Some(EisRequest::DeviceStartEmulating(started)) => started.sequence,
            other => panic!("the program did not take the device: {other:?}"),
        }
    }

    /// Takes no more input from `device`, and lets the program hear it.
    fn holds_back(&self, device: &request::Device, desk: &Desk) {
        let before = in_use(desk);
        device.paused();
        self.context.flush().unwrap();
        wait_until_in_use(desk, before - 1);
    }

    /// What the program does next with a device, and which.
    fn sees(&mut self) -> (request::Device, Seen) {
        let did = self.next().expect("the program left");
        let device = did.device().expect("it does something else").clone();
        let seen = match did {
            EisRequest::PointerMotionAbsolute(moved) => Seen::MoveTo(Point {
                x: moved.dx_absolute,
                y: moved.dy_absolute,
            }),
            EisRequest::PointerMotion(moved) => Seen::MoveBy(moved.dx, moved.dy),
            EisRequest::Button(turned) => Seen::Button(
                turned.button,
                turned.state == eis::button::ButtonState::Press,
            ),
            EisRequest::ScrollDiscrete(turned) => {
                Seen::Scroll(turned.discrete_dx, turned.discrete_dy)
            }
            EisRequest::KeyboardKey(turned) => {
                Seen::Key(turned.key, turned.state == eis::keyboard::KeyState::Press)
            }
            other => panic!("the program did {other:?}"),
        };
        // Nothing is done until the frame that holds it is over.
        let over = self.next();
        assert!(matches!(over, Some(EisRequest::Frame(_))), "got {over:?}");
        (device, seen)
    }
}

/// What a desktop sees a program do.
#[derive(Debug, PartialEq)]
enum Seen {
    MoveTo(Point),
    MoveBy(f32, f32),
    Scroll(i32, i32),
    /// A button of Linux, and whether it goes down.
    Button(u32, bool),
    /// The same for a key.
    Key(u32, bool),
}

/// The next message of the program, or `None` once it left.
fn next_request(context: &eis::Context) -> Option<eis::Request> {
    loop {
        match context.pending_request() {
            Some(PendingRequestResult::Request(request)) => return Some(request),
            Some(broken) => panic!("the program did not follow the protocol: {broken:?}"),
            None => {}
        }
        let mut readable = [PollFd::new(context, PollFlags::IN)];
        let ready = poll(&mut readable, Some(&DEADLINE)).unwrap();
        assert_ne!(ready, 0, "the program said nothing");
        context.read().ok()?;
    }
}

/// A program that holds what a desktop offered, the desktop, its pointer,
/// the one that is told where to go, and its keyboard.
///
/// A test that keeps them in this order lets the desktop go first at its
/// end, which ends the connection: nothing the program gets wrong about its
/// own leaving makes the test hang.
fn a_desk() -> (Desk, PlayedDesktop, request::Device, request::Device) {
    let (near, far) = UnixStream::pair().unwrap();
    let reaching = thread::spawn(move || Desk::reached_through(near));
    let mut desktop = PlayedDesktop::asked_through(far);
    // First, so that what is done on the other is not done there by chance.
    desktop.offers_a_mouse();
    let pointer = desktop.offers_a_pointer();
    let keyboard = desktop.offers_a_keyboard();
    let desk = reaching.join().unwrap().unwrap();
    (desk, desktop, pointer, keyboard)
}

/// How many devices `desk` may use: none once the connection is over.
fn in_use(desk: &Desk) -> usize {
    match &*desk.offered.now() {
        Offer::Devices(devices) => devices.in_use.len(),
        Offer::Over(_) => 0,
    }
}

fn wait_until_in_use(desk: &Desk, wanted: usize) {
    let deadline = Instant::now() + PATIENCE;
    while in_use(desk) != wanted {
        assert!(Instant::now() < deadline, "the desktop was not heard");
        thread::sleep(Duration::from_millis(1));
    }
}

const HERE: Point = Point { x: 10.5, y: 20.0 };
const THERE: Point = Point {
    x: 2_559.0,
    y: 1_439.5,
};

const LEFT: Switch = Switch::Button(Button::Left);
const BTN_LEFT: u32 = 0x110;
const CONTROL: Switch = Switch::Key(Key(0xE0));
const KEY_LEFTCTRL: u32 = 29;

#[test]
fn what_is_done_is_seen_in_order_on_the_device_it_is_for() {
    let (desk, mut desktop, pointer, keyboard) = a_desk();
    let letter = Switch::Key(Key(0x04));

    for action in [
        Action::MoveTo(HERE),
        Action::Press(CONTROL),
        Action::Press(LEFT),
        Action::MoveTo(THERE),
        Action::Release(LEFT),
        Action::Press(letter),
        Action::Release(letter),
        Action::Release(CONTROL),
    ] {
        assert!(desk.inject(action).unwrap(), "{action:?} was left out");
    }

    for (device, expected) in [
        (&pointer, Seen::MoveTo(HERE)),
        (&keyboard, Seen::Key(KEY_LEFTCTRL, true)),
        (&pointer, Seen::Button(BTN_LEFT, true)),
        (&pointer, Seen::MoveTo(THERE)),
        (&pointer, Seen::Button(BTN_LEFT, false)),
        (&keyboard, Seen::Key(30, true)),
        (&keyboard, Seen::Key(30, false)),
        (&keyboard, Seen::Key(KEY_LEFTCTRL, false)),
    ] {
        assert_eq!(desktop.sees(), (device.clone(), expected));
    }
}

#[test]
fn a_notch_of_the_wheel_is_a_notch_and_a_part_of_one_that_part() {
    let (desk, mut desktop, pointer, _) = a_desk();

    for (right, down) in [(0, Wheel::NOTCH), (0, -30), (-Wheel::NOTCH, 1)] {
        let turned = Action::Scroll(Wheel { right, down });
        assert!(desk.inject(turned).unwrap());
    }

    for (right, down) in [(0, 120), (0, -30), (-120, 1)] {
        assert_eq!(desktop.sees(), (pointer.clone(), Seen::Scroll(right, down)));
    }
}

#[test]
fn a_motion_is_as_far_as_the_mouse_was_moved_parts_of_a_count_too() {
    let (near, far) = UnixStream::pair().unwrap();
    let reaching = thread::spawn(move || Desk::reached_through(near));
    let mut desktop = PlayedDesktop::asked_through(far);
    let mouse = desktop.offers_a_mouse();
    let pointer = desktop.offers_a_pointer();
    desktop.offers_a_keyboard();
    let desk = reaching.join().unwrap().unwrap();

    for action in [
        Action::MoveTo(HERE),
        Action::Press(LEFT),
        Action::MoveBy(Motion {
            right: 3 * 256,
            down: -64,
        }),
        // Let go of where it was pressed, not where it was moved.
        Action::Release(LEFT),
    ] {
        assert!(desk.inject(action).unwrap(), "{action:?} was left out");
    }

    for (device, expected) in [
        (&pointer, Seen::MoveTo(HERE)),
        (&pointer, Seen::Button(BTN_LEFT, true)),
        (&mouse, Seen::MoveBy(3.0, -0.25)),
        (&pointer, Seen::Button(BTN_LEFT, false)),
    ] {
        assert_eq!(desktop.sees(), (device.clone(), expected));
    }
}

#[test]
fn every_button_is_the_one_linux_knows_it_as() {
    let (desk, mut desktop, pointer, _) = a_desk();

    for (button, code) in [
        (Button::Left, 0x110),
        (Button::Right, 0x111),
        (Button::Middle, 0x112),
        (Button::Back, 0x113),
        (Button::Forward, 0x114),
    ] {
        let pressed = Action::Press(Switch::Button(button));
        assert!(desk.inject(pressed).unwrap());
        assert_eq!(desktop.sees(), (pointer.clone(), Seen::Button(code, true)));
    }
}

#[test]
fn a_key_that_linux_does_not_have_is_left_out() {
    let (desk, mut desktop, pointer, _) = a_desk();

    let unknown = Action::Press(Switch::Key(Key(0xFF)));
    assert!(!desk.inject(unknown).unwrap());
    desk.inject(Action::MoveTo(HERE)).unwrap();

    assert_eq!(desktop.sees(), (pointer, Seen::MoveTo(HERE)));
}

#[test]
fn a_desktop_whose_messages_arrive_in_pieces_is_understood() {
    // Less than the head of a message, so that none comes whole.
    const PIECE: usize = 7;
    let (near, mut relayed) = UnixStream::pair().unwrap();
    let (mut from_desktop, far) = UnixStream::pair().unwrap();
    let mut to_desktop = from_desktop.try_clone().unwrap();
    let mut to_program = relayed.try_clone().unwrap();
    // Each ends when the side it reads from does.
    thread::spawn(move || {
        let mut piece = [0; PIECE];
        while let Ok(length @ 1..) = from_desktop.read(&mut piece) {
            if to_program.write_all(&piece[..length]).is_err() {
                break;
            }
            // Time to be woken up by this one alone, every now and then.
            thread::yield_now();
        }
        let _ = to_program.shutdown(Shutdown::Both);
    });
    thread::spawn(move || {
        let _ = std::io::copy(&mut relayed, &mut to_desktop);
        let _ = to_desktop.shutdown(Shutdown::Both);
    });
    let reaching = thread::spawn(move || Desk::reached_through(near));

    let mut desktop = PlayedDesktop::asked_through(far);
    let pointer = desktop.offers_a_pointer();
    desktop.offers_a_mouse();
    desktop.offers_a_keyboard();
    let desk = reaching.join().unwrap().unwrap();
    desk.inject(Action::MoveTo(HERE)).unwrap();
    let seen = desktop.sees();
    // Before the program does, as in every test here.
    drop(desktop);

    assert_eq!(seen, (pointer, Seen::MoveTo(HERE)));
}

#[test]
fn a_pointer_that_is_held_back_stays_where_it_is_until_it_is_let_go() {
    let (desk, mut desktop, pointer, _) = a_desk();

    desktop.holds_back(&pointer, &desk);
    assert!(!desk.inject(Action::MoveTo(HERE)).unwrap());
    let uses = desktop.accepts(&pointer);
    wait_until_in_use(&desk, 3);
    assert!(desk.inject(Action::MoveTo(THERE)).unwrap());

    // Told apart from the uses before, the first of each device, and the
    // move in between is left out.
    assert_eq!(uses, 4);
    assert_eq!(desktop.sees(), (pointer, Seen::MoveTo(THERE)));
}

#[test]
fn a_device_that_is_held_back_does_not_hold_back_the_other() {
    let (desk, mut desktop, pointer, keyboard) = a_desk();

    desktop.holds_back(&keyboard, &desk);
    assert!(!desk.inject(Action::Press(CONTROL)).unwrap());
    assert!(desk.inject(Action::Press(LEFT)).unwrap());
    assert_eq!(
        desktop.sees(),
        (pointer.clone(), Seen::Button(BTN_LEFT, true))
    );

    desktop.accepts(&keyboard);
    wait_until_in_use(&desk, 3);
    desktop.holds_back(&pointer, &desk);
    assert!(!desk.inject(Action::MoveTo(HERE)).unwrap());
    assert!(desk.inject(Action::Press(CONTROL)).unwrap());
    assert_eq!(desktop.sees(), (keyboard, Seen::Key(KEY_LEFTCTRL, true)));
}

#[test]
fn what_is_let_go_of_while_there_is_no_device_for_it_comes_up_on_the_next_one() {
    let (desk, mut desktop, old, _) = a_desk();
    desk.inject(Action::Press(LEFT)).unwrap();
    assert_eq!(desktop.sees(), (old.clone(), Seen::Button(BTN_LEFT, true)));

    // As KDE does when its displays change, which goes on holding the
    // button on the new one.
    old.remove();
    desktop.context.flush().unwrap();
    wait_until_in_use(&desk, 2);
    assert!(!desk.inject(Action::Release(LEFT)).unwrap());
    let new = desktop.offers_a_pointer();
    let seen = desktop.sees();
    wait_until_in_use(&desk, 3);
    desk.inject(Action::MoveTo(HERE)).unwrap();

    assert_ne!(old, new);
    assert_eq!(seen, (new.clone(), Seen::Button(BTN_LEFT, false)));
    // Once, and the new one is used from then on.
    assert_eq!(desktop.sees(), (new, Seen::MoveTo(HERE)));
}

#[test]
fn a_desktop_that_does_not_read_is_told_nothing_new_but_what_is_let_go_of() {
    // Far more than the socket has room for.
    const MOVES: u16 = 60_000;
    let (desk, mut desktop, ..) = a_desk();

    desk.inject(Action::Press(LEFT)).unwrap();
    let mut left_out = 0;
    for x in 0..MOVES {
        let place = Point {
            x: x.into(),
            y: 0.0,
        };
        left_out += u16::from(!desk.inject(Action::MoveTo(place)).unwrap());
    }
    let pressed = desk.inject(Action::Press(CONTROL)).unwrap();
    let released = desk.inject(Action::Release(LEFT)).unwrap();
    // Room again: what comes now goes, after what went before.
    desktop.context.read().unwrap();
    desk.inject(Action::MoveTo(THERE)).unwrap();

    assert!(left_out > MOVES / 2, "only {left_out} moves were left out");
    assert!(!pressed && released);
    let mut others = Vec::new();
    loop {
        match desktop.sees().1 {
            Seen::MoveTo(THERE) => break,
            Seen::MoveTo(_) => {}
            other => others.push(other),
        }
    }
    let button = |down| Seen::Button(BTN_LEFT, down);
    assert_eq!(others, [button(true), button(false)]);
}

#[test]
fn once_the_desktop_leaves_nothing_is_done_any_more() {
    let (desk, desktop, ..) = a_desk();

    drop(desktop);
    wait_until_in_use(&desk, 0);

    for action in [Action::MoveTo(HERE), Action::Release(LEFT)] {
        let refused = desk.inject(action);
        assert!(matches!(refused, Err(InputError::Ended)), "got {refused:?}");
    }
}

#[test]
fn a_desktop_that_leaves_before_it_offers_everything_is_a_failure() {
    let (near, far) = UnixStream::pair().unwrap();
    let reaching = thread::spawn(move || Desk::reached_through(near));

    let mut desktop = PlayedDesktop::asked_through(far);
    desktop.offers_a_pointer();
    drop(desktop);

    let Err(InputError::Backend(error)) = reaching.join().unwrap() else {
        panic!("a pointer alone was taken for enough");
    };
    assert!(
        !matches!(error.downcast_ref(), Some(DeskError::NotAll)),
        "waited for a desktop that had left"
    );
}

#[test]
fn a_desktop_that_offers_nothing_is_not_waited_for_for_ever() {
    let offered = Offered::default();

    let failed = offered.wait_for_all(Duration::ZERO);

    let Err(InputError::Backend(error)) = failed else {
        panic!("got {failed:?}");
    };
    assert!(matches!(error.downcast_ref(), Some(DeskError::NotAll)));
}

#[test]
fn a_program_that_gives_control_up_leaves() {
    let (desk, mut desktop, ..) = a_desk();

    let leaving = thread::spawn(move || drop(desk));

    let left = desktop.next();
    drop(desktop);
    leaving.join().unwrap();
    assert!(
        matches!(left, None | Some(EisRequest::Disconnect)),
        "got {left:?}"
    );
}
