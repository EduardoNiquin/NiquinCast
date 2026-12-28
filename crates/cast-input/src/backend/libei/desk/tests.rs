//! The connection, with a desktop played by the test at its other end.

use std::io::{Read, Write};
use std::time::Instant;

use reis::eis;
use reis::handshake::EisHandshaker;
use reis::request::{self, EisRequest, EisRequestConverter, PointerMotionAbsolute, Seat};
use rustix::time::Timespec;

use super::*;

/// How long the desktop of a test waits for what must come.
const DEADLINE: Timespec = Timespec {
    tv_sec: 5,
    tv_nsec: 0,
};

/// A desktop that has greeted a program and was asked for a pointer.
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
        let offered = request::DeviceCapability::Pointer
            | request::DeviceCapability::PointerAbsolute
            | request::DeviceCapability::Button;
        let seat = requests.handle().add_seat(Some("seat"), offered);
        let mut desktop = Self {
            context,
            requests,
            seat,
        };
        desktop.context.flush().unwrap();

        let Some(EisRequest::Bind(asked)) = desktop.next() else {
            panic!("the program did not ask for a device");
        };
        assert_eq!(
            asked.capabilities,
            request::DeviceCapability::PointerAbsolute
        );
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

    /// Offers a pointer, and returns it once the program holds it, with
    /// the number by which it tells this use of it apart.
    fn offers_a_pointer(&mut self) -> (request::Device, u32) {
        let pointer = self.seat.add_device(
            Some("pointer"),
            eis::device::DeviceType::Virtual,
            request::DeviceCapability::PointerAbsolute.into(),
            |device| device.device().region(0, 0, 2_560, 1_440, 1.0),
        );
        self.context.flush().unwrap();
        // A desktop of this version waits to hear it before it goes on.
        let said = self.next();
        assert!(matches!(said, Some(EisRequest::Ready(_))), "got {said:?}");
        let uses = self.lets_move(&pointer);
        (pointer, uses)
    }

    /// Accepts input from `pointer`, and returns the number of this use.
    fn lets_move(&mut self, pointer: &request::Device) -> u32 {
        pointer.resumed();
        self.context.flush().unwrap();
        match self.next() {
            Some(EisRequest::DeviceStartEmulating(started)) => started.sequence,
            other => panic!("the program did not take the pointer: {other:?}"),
        }
    }

    /// Where the program moves the pointer next, and which pointer.
    fn sees_a_move(&mut self) -> (request::Device, Point) {
        let Some(EisRequest::PointerMotionAbsolute(moved)) = self.next() else {
            panic!("the pointer was not moved");
        };
        // Nothing is moved until the frame that holds it is over.
        assert!(matches!(self.next(), Some(EisRequest::Frame(_))));
        let PointerMotionAbsolute {
            device,
            dx_absolute: x,
            dy_absolute: y,
            ..
        } = moved;
        (device, Point { x, y })
    }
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

/// A program that holds the pointer a desktop offered, the desktop, and the
/// pointer.
///
/// A test that keeps them in this order lets the desktop go first at its
/// end, which ends the connection: nothing the program gets wrong about its
/// own leaving makes the test hang.
fn a_desk() -> (Desk, PlayedDesktop, request::Device) {
    let (near, far) = UnixStream::pair().unwrap();
    let reaching = thread::spawn(move || Desk::reached_through(near));
    let mut desktop = PlayedDesktop::asked_through(far);
    let (pointer, _) = desktop.offers_a_pointer();
    let desk = reaching.join().unwrap().unwrap();
    (desk, desktop, pointer)
}

/// Waits until `desk` offers a pointer, or none, as `wanted`.
fn wait_until_offered(desk: &Desk, wanted: bool) {
    let deadline = Instant::now() + PATIENCE;
    while matches!(&*desk.offered.now(), Offer::Pointer(_)) != wanted {
        assert!(Instant::now() < deadline, "the desktop was not heard");
        thread::sleep(Duration::from_millis(1));
    }
}

const HERE: Point = Point { x: 10.5, y: 20.0 };
const THERE: Point = Point {
    x: 2_559.0,
    y: 1_439.5,
};

#[test]
fn the_pointer_goes_where_it_is_told_place_after_place() {
    let (desk, mut desktop, pointer) = a_desk();

    desk.move_pointer(HERE).unwrap();
    desk.move_pointer(THERE).unwrap();

    assert_eq!(desktop.sees_a_move(), (pointer.clone(), HERE));
    assert_eq!(desktop.sees_a_move(), (pointer, THERE));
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
    let (pointer, _) = desktop.offers_a_pointer();
    let desk = reaching.join().unwrap().unwrap();
    desk.move_pointer(HERE).unwrap();
    let seen = desktop.sees_a_move();
    // Before the program does, as in every test here.
    drop(desktop);

    assert_eq!(seen, (pointer, HERE));
}

#[test]
fn a_pointer_that_is_held_back_stays_where_it_is_until_it_is_let_go() {
    let (desk, mut desktop, pointer) = a_desk();

    pointer.paused();
    desktop.context.flush().unwrap();
    wait_until_offered(&desk, false);
    desk.move_pointer(HERE).unwrap();
    let uses = desktop.lets_move(&pointer);
    wait_until_offered(&desk, true);
    desk.move_pointer(THERE).unwrap();

    // Told apart from the use before, and the move in between is left out.
    assert_eq!(uses, 2);
    assert_eq!(desktop.sees_a_move(), (pointer, THERE));
}

#[test]
fn a_pointer_that_takes_the_place_of_another_is_moved_instead() {
    let (desk, mut desktop, old) = a_desk();

    old.remove();
    desktop.context.flush().unwrap();
    wait_until_offered(&desk, false);
    let (new, _) = desktop.offers_a_pointer();
    wait_until_offered(&desk, true);
    desk.move_pointer(HERE).unwrap();

    assert_ne!(old, new);
    assert_eq!(desktop.sees_a_move(), (new, HERE));
}

#[test]
fn a_desktop_that_does_not_read_is_not_told_the_whole_way() {
    // Far more than the socket has room for.
    const MOVES: u16 = 60_000;
    let (desk, mut desktop, _) = a_desk();

    for x in 0..MOVES {
        desk.move_pointer(Point {
            x: x.into(),
            y: 0.0,
        })
        .unwrap();
    }
    // Room again: what comes now goes, after what went before.
    let mut seen = 0;
    desktop.context.read().unwrap();
    desk.move_pointer(THERE).unwrap();
    while desktop.sees_a_move().1 != THERE {
        seen += 1;
    }

    assert!(seen < MOVES / 2, "it was told of {seen} moves");
}

#[test]
fn once_the_desktop_leaves_nothing_is_moved_any_more() {
    let (desk, desktop, _) = a_desk();

    drop(desktop);
    wait_until_offered(&desk, false);

    for _ in 0..2 {
        let refused = desk.move_pointer(HERE);
        assert!(matches!(refused, Err(InputError::Ended)), "got {refused:?}");
    }
}

#[test]
fn a_desktop_that_leaves_before_it_offers_a_pointer_is_a_failure() {
    let (near, far) = UnixStream::pair().unwrap();
    let reaching = thread::spawn(move || Desk::reached_through(near));

    drop(PlayedDesktop::asked_through(far));

    let failed = reaching.join().unwrap();
    assert!(
        matches!(failed, Err(InputError::Backend(_))),
        "got {failed:?}"
    );
}

#[test]
fn a_desktop_that_offers_nothing_is_not_waited_for_for_ever() {
    let offered = Offered::default();

    let failed = offered.wait_for_a_pointer(Duration::ZERO);

    let Err(InputError::Backend(error)) = failed else {
        panic!("got {failed:?}");
    };
    assert!(matches!(error.downcast_ref(), Some(DeskError::NoPointer)));
}

#[test]
fn a_program_that_gives_the_pointer_up_leaves() {
    let (desk, mut desktop, _) = a_desk();

    let leaving = thread::spawn(move || drop(desk));

    let left = desktop.next();
    drop(desktop);
    leaving.join().unwrap();
    assert!(
        matches!(left, None | Some(EisRequest::Disconnect)),
        "got {left:?}"
    );
}
