//! A host and the clients that come to it: whom it streams to, and what it
//! tells the others.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::{Button, Codec, Input, Key, Size, Switch};
use cast_input::Action;
use cast_input::backend::synthetic::SyntheticInjector;
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_render::backend::null::NullRenderer;
use cast_session::SessionError;
use cast_transport::backend::loopback::{LoopbackAddress, listen};
use cast_transport::{Connection, Delivery, Received, TransportError};

use crate::common::serving::{Factory, ServingHost, client};
use crate::common::{
    PATIENCE, eventually, next_message, start_client, synthetic_capturer, video_message,
};

/// Room for more than any client here leaves unread.
const ROOMY: NonZeroUsize = NonZeroUsize::new(4_096).unwrap();

/// What a client waits for its host's greeting before it gives up, by the
/// protocol. Whoever hears of a refusal hears of it long before.
const GREETING_PATIENCE: Duration = Duration::from_secs(5);

/// Time for a host to do what it must not.
const SETTLE: Duration = Duration::from_millis(200);

fn host_with(factory: &Arc<Factory>) -> (ServingHost, LoopbackAddress) {
    let (listener, address) = listen(ROOMY);
    (ServingHost::on(listener, factory), address)
}

fn hello(version: u16, codecs: &[Codec]) -> Message {
    Message::Hello {
        version,
        codecs: codecs.to_vec(),
        window: None,
    }
}

fn say(peer: &mut Connection, message: &Message) {
    peer.sender
        .send(Delivery::Reliable, message.encode())
        .unwrap();
}

/// Connects as client `number` and greets.
fn greeted(address: &LoopbackAddress, number: u8) -> Connection {
    let mut connection = address.connect(client(number));
    say(&mut connection, &hello(PROTOCOL_VERSION, &[Codec::Raw]));
    let greeting = next_message(&mut connection);
    assert_eq!(greeting, Some(hello(PROTOCOL_VERSION, &[Codec::Raw])));
    connection
}

/// Waits for the next frame, or fails with what came instead.
fn expect_frame(connection: &mut Connection) {
    let came = next_message(connection);
    assert!(matches!(came, Some(Message::Video(_))), "got {came:?}");
}

/// What `connection` is refused for, once the frames before are read.
fn refusal(connection: &mut Connection) -> Refusal {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        match next_message(connection) {
            Some(Message::Video(_)) => {}
            Some(Message::Refused(why)) => return why,
            other => panic!("the client was told {other:?}"),
        }
    }
    panic!("the client was never refused");
}

/// Waits until client `number` is streamed to. A client that comes just as
/// the one before leaves may still be told that the host is busy.
fn served_in_the_end(address: &LoopbackAddress, number: u8) -> Connection {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let mut connection = greeted(address, number);
        match next_message(&mut connection) {
            Some(Message::Video(_)) => return connection,
            Some(Message::Refused(Refusal::Busy)) if Instant::now() < deadline => {}
            other => panic!("the client got {other:?}"),
        }
    }
}

#[test]
fn a_client_that_comes_while_another_is_streamed_to_is_told_at_once_that_the_host_is_busy() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);
    let mut first = greeted(&address, 1);
    expect_frame(&mut first);

    let came = Instant::now();
    let second = start_client(address.connect(client(2)), NullRenderer).finished();
    let took = came.elapsed();

    assert!(
        matches!(second, Err(SessionError::Refused(Refusal::Busy))),
        "the second client ended with {second:?}"
    );
    assert!(took < GREETING_PATIENCE / 2, "it was told after {took:?}");
    // The first one never noticed.
    let sent = Instant::now();
    say(
        &mut first,
        &Message::Ping {
            asked: Duration::from_micros(7),
        },
    );
    let answered = loop {
        match next_message(&mut first) {
            Some(Message::Video(_)) if sent.elapsed() < PATIENCE => {}
            other => break other,
        }
    };
    assert!(
        matches!(answered, Some(Message::Pong { .. })),
        "{answered:?}"
    );
    assert_eq!(factory.opened_for(), [client(1)]);
    drop(first);
    host.stopped();
}

#[test]
fn a_busy_host_does_not_wait_for_a_client_to_greet_before_it_says_so() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);
    let mut first = greeted(&address, 1);
    expect_frame(&mut first);

    let mut silent = address.connect(client(2));

    assert!(matches!(
        next_message(&mut silent),
        Some(Message::Hello { .. })
    ));
    assert_eq!(refusal(&mut silent), Refusal::Busy);
    drop((first, silent));
    host.stopped();
}

#[test]
fn once_a_client_has_left_the_next_one_is_streamed_to() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);

    for number in [1, 2, 3] {
        let mut connection = served_in_the_end(&address, number);
        connection.sender.close().unwrap();
    }

    assert_eq!(factory.opened_for(), [client(1), client(2), client(3)]);
    assert_eq!(factory.most_alive(), 1);
    host.stopped();
}

#[test]
fn a_client_that_comes_again_takes_over_from_its_own_connection() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);
    let mut older = greeted(&address, 1);
    expect_frame(&mut older);

    // The older connection is still there, and nobody takes what comes.
    let came = Instant::now();
    let mut newer = greeted(&address, 1);
    expect_frame(&mut newer);
    let took = came.elapsed();

    assert!(took < GREETING_PATIENCE / 2, "it waited {took:?}");
    assert_eq!(refusal(&mut older), Refusal::Replaced);
    // One was gone before the other was opened.
    assert_eq!(factory.opened_for(), [client(1), client(1)]);
    assert_eq!(factory.most_alive(), 1);
    // And the place is still that client's alone.
    assert_eq!(refusal(&mut greeted(&address, 2)), Refusal::Busy);
    drop((older, newer));
    host.stopped();
}

#[test]
fn nothing_is_opened_for_a_client_that_does_not_greet_as_it_has_to() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);

    for said in [
        hello(PROTOCOL_VERSION - 1, &[]).encode(),
        hello(PROTOCOL_VERSION, &[Codec::Hevc]).encode(),
        Message::KeyframeRequest.encode(),
        b"GET / HTTP/1.1".to_vec(),
    ] {
        let mut stranger = address.connect(client(1));
        stranger.sender.send(Delivery::Reliable, said).unwrap();
        drop(stranger);
    }
    let _silent = address.connect(client(2));
    std::thread::sleep(SETTLE);

    assert_eq!(factory.opened_for(), []);
    host.stopped();
}

#[test]
fn a_client_that_says_nothing_keeps_no_other_waiting() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);
    let _silent = [1, 2, 3].map(|number| address.connect(client(number)));

    let came = Instant::now();
    let mut connection = greeted(&address, 4);
    expect_frame(&mut connection);
    let took = came.elapsed();

    assert!(took < GREETING_PATIENCE / 2, "it waited {took:?}");
    drop(connection);
    host.stopped();
}

#[test]
fn no_more_clients_are_attended_to_at_once_than_a_host_has_room_for() {
    /// One that could be streamed to and eight at the door.
    const MOST: usize = 9;
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);

    let mut silent: Vec<_> = (1..=12)
        .map(|number| address.connect(client(number)))
        .collect();
    let mut greeted = 0;
    let mut count_the_greeted = || {
        for client in &mut silent {
            let heard = client.receiver.recv(Duration::ZERO).unwrap();
            greeted += usize::from(matches!(heard, Received::Message(..)));
        }
        greeted
    };
    assert!(eventually(|| count_the_greeted() >= MOST));
    std::thread::sleep(SETTLE);
    let greeted = count_the_greeted();

    assert_eq!(greeted, MOST);
    // Room is made as they go.
    silent.drain(..MOST);
    let next = next_message(&mut silent[0]);
    assert!(matches!(next, Some(Message::Hello { .. })), "got {next:?}");
    drop(silent);
    host.stopped();
}

#[test]
fn a_greeting_that_turns_a_client_away_has_the_time_to_arrive() {
    // Of another version, and without a codec of the host's: the host's own
    // greeting says why, if the connection lasts until it is read.
    for greeting in [
        hello(PROTOCOL_VERSION - 1, &[]),
        hello(PROTOCOL_VERSION, &[Codec::Hevc]),
    ] {
        let factory = Factory::of_a_test_pattern();
        let (host, address) = host_with(&factory);
        let mut stranger = address.connect(client(1));
        say(&mut stranger, &greeting);

        assert!(matches!(
            next_message(&mut stranger),
            Some(Message::Hello { .. })
        ));
        // It is the client that hangs up.
        let after = stranger.receiver.recv(SETTLE);
        assert!(matches!(after, Ok(Received::TimedOut)), "got {after:?}");
        drop(stranger);
        host.stopped();
    }
}

#[test]
fn a_client_is_told_that_there_is_no_screen_and_the_next_one_is_served() {
    let refuses = Mutex::new(true);
    let factory = Factory::opening(move || {
        if std::mem::take(&mut *refuses.lock().unwrap()) {
            return Err("/home/somebody/secret could not be read".into());
        }
        Ok(Box::new(synthetic_capturer(None)))
    });
    let (host, address) = host_with(&factory);

    let first = start_client(address.connect(client(1)), NullRenderer).finished();

    assert!(
        matches!(first, Err(SessionError::Refused(Refusal::NoScreen))),
        "the client ended with {first:?}"
    );
    drop(served_in_the_end(&address, 2));
    host.stopped();
}

/// A source that gives some frames and then fails.
struct Fails {
    frames: Box<dyn Capturer>,
}

impl Capturer for Fails {
    fn epoch(&self) -> Instant {
        self.frames.epoch()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        match self.frames.next_frame(timeout)? {
            Captured::Ended => Err(CaptureError::Backend("the cable was pulled".into())),
            captured => Ok(captured),
        }
    }
}

#[test]
fn a_stream_that_fails_ends_for_its_client_alone_which_is_told() {
    let factory = Factory::opening(|| {
        Ok(Box::new(Fails {
            frames: Box::new(synthetic_capturer(Some(3))),
        }))
    });
    let (host, address) = host_with(&factory);

    for number in [1, 2] {
        let mut connection = served_in_the_end(&address, number);
        assert_eq!(refusal(&mut connection), Refusal::NoScreen);
    }

    host.stopped();
}

#[test]
fn a_client_that_breaks_the_rules_or_vanishes_does_not_take_the_host_down() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);

    let mut breaks_the_rules = served_in_the_end(&address, 1);
    let video = Message::decode(video_message(0)).unwrap();
    say(&mut breaks_the_rules, &video);
    let lost = eventually(|| {
        let received = breaks_the_rules.receiver.recv(PATIENCE);
        matches!(received, Err(TransportError::Lost(_)))
    });
    assert!(lost, "it was streamed to all the same");
    drop(served_in_the_end(&address, 2));

    drop(served_in_the_end(&address, 3));
    host.stopped();
}

/// A factory that opens only once its test lets it, for as long as that
/// takes.
fn held_up() -> (Arc<Factory>, mpsc::Sender<()>) {
    let (let_go, held_up) = mpsc::channel();
    let held_up = Mutex::new(held_up);
    let factory = Factory::opening(move || {
        // It ends when the test lets go of the other end.
        let _ = held_up.lock().unwrap().recv_timeout(2 * PATIENCE);
        Ok(Box::new(synthetic_capturer(None)))
    });
    (factory, let_go)
}

#[test]
fn a_client_is_greeted_before_the_screen_is_opened_and_waits_for_it() {
    let (factory, let_go) = held_up();
    let (host, address) = host_with(&factory);

    let mut connection = greeted(&address, 1);

    let meanwhile = connection.receiver.recv(SETTLE).unwrap();
    assert_eq!(meanwhile, Received::TimedOut);
    let_go.send(()).unwrap();
    expect_frame(&mut connection);
    drop(connection);
    host.stopped();
}

#[test]
fn a_question_asked_while_the_screen_is_opened_is_answered_by_the_clock_of_the_stream() {
    let ask = |connection: &mut Connection| {
        let asked = Duration::ZERO;
        say(connection, &Message::Ping { asked });
        Instant::now()
    };
    let hear = |connection: &mut Connection| loop {
        match next_message(connection) {
            Some(Message::Pong { heard, .. }) => return heard,
            Some(Message::Video(_)) => {}
            other => panic!("the client was told {other:?}"),
        }
    };
    let (factory, let_go) = held_up();
    let (host, address) = host_with(&factory);
    let mut connection = greeted(&address, 1);

    let first_asked = ask(&mut connection);
    std::thread::sleep(SETTLE);
    let_go.send(()).unwrap();
    let first = hear(&mut connection);
    let second_asked = Instant::now();
    ask(&mut connection);
    let second = hear(&mut connection);

    // What passed by the clock of the host is what passed here: a clock
    // that only began with the screen would have missed the wait.
    let passed = second_asked.duration_since(first_asked);
    assert!(passed >= SETTLE);
    assert!(
        second.saturating_sub(first) + Duration::from_millis(1) >= passed,
        "{passed:?} passed, and {first:?} to {second:?} by the host"
    );
    drop(connection);
    host.stopped();
}

#[test]
fn a_host_stops_while_its_user_is_asked_for_the_screen() {
    let (factory, let_go) = held_up();
    let (host, address) = host_with(&factory);
    let mut connection = greeted(&address, 1);
    assert!(eventually(|| !factory.opened_for().is_empty()));

    host.stopped();

    // Closed in order, and not lost.
    assert_eq!(next_message(&mut connection), None);
    drop(let_go);
}

#[test]
fn a_client_that_comes_again_while_the_screen_is_opened_does_not_have_it_opened_twice_at_once() {
    let (factory, let_go) = held_up();
    let (host, address) = host_with(&factory);
    let mut older = greeted(&address, 1);
    assert!(eventually(|| !factory.opened_for().is_empty()));

    let mut newer = greeted(&address, 1);
    std::thread::sleep(SETTLE);
    let meanwhile = factory.opened_for().len();
    let_go.send(()).unwrap();
    let_go.send(()).unwrap();

    expect_frame(&mut newer);
    assert_eq!(meanwhile, 1);
    assert_eq!(refusal(&mut older), Refusal::Replaced);
    assert_eq!(factory.most_alive(), 1);
    drop((older, newer));
    host.stopped();
}

/// A test pattern that passes for a display of the desktop.
struct Display(Box<dyn Capturer>);

impl Capturer for Display {
    fn epoch(&self) -> Instant {
        self.0.epoch()
    }

    fn region(&self) -> Option<Region> {
        let size = Size::new(1_920, 1_080);
        Some(Region { x: 0, y: 0, size })
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.0.next_frame(timeout)
    }
}

#[test]
fn what_an_older_connection_holds_down_is_up_before_anything_is_opened_for_the_newer_one() {
    let held = [
        Switch::Key(Key(0xE1)),
        Switch::Key(Key(0x04)),
        Switch::Button(Button::Left),
    ];
    let desktop = SyntheticInjector::default();
    // What had been done on the desktop each time a client's stages were
    // to be opened.
    let done_before: Arc<Mutex<Vec<Vec<Action>>>> = Arc::default();
    let factory = Factory::controlling(desktop.clone(), {
        let (desktop, done_before) = (desktop.clone(), Arc::clone(&done_before));
        move || {
            done_before.lock().unwrap().push(desktop.actions());
            Ok(Box::new(Display(Box::new(synthetic_capturer(None)))))
        }
    });
    let (host, address) = host_with(&factory);
    let mut older = greeted(&address, 1);
    let allowed = Some(Message::Control { allowed: true });
    assert_eq!(next_message(&mut older), allowed);
    for switch in held {
        say(&mut older, &Message::Input(Input::Down(switch)));
    }
    assert!(eventually(|| desktop.actions().len() == held.len()));

    // The older connection neither lets go nor ends.
    let mut newer = greeted(&address, 1);
    assert_eq!(next_message(&mut newer), allowed);

    let done_before = done_before.lock().unwrap().clone();
    assert_eq!(done_before.len(), 2);
    let at_the_second = &done_before[1];
    assert_eq!(at_the_second[..held.len()], held.map(Action::Press));
    let up = &at_the_second[held.len()..];
    assert!(
        up.len() == held.len() && held.iter().all(|&key| up.contains(&Action::Release(key))),
        "let go of by then: {up:?}"
    );
    drop((older, newer));
    host.stopped();
}

#[test]
fn a_host_that_stops_ends_the_stream_in_order() {
    let factory = Factory::of_a_test_pattern();
    let (host, address) = host_with(&factory);
    let mut connection = served_in_the_end(&address, 1);

    host.ask_to_stop();

    let deadline = Instant::now() + PATIENCE;
    while let Some(message) = next_message(&mut connection) {
        assert!(matches!(message, Message::Video(_)), "got {message:?}");
        assert!(Instant::now() < deadline, "the host never closed");
    }
    host.finished();
}

#[test]
fn a_fault_of_the_host_itself_ends_it_instead_of_being_kept_quiet() {
    let factory = Factory::opening(|| panic!("broken on purpose"));
    let (host, address) = host_with(&factory);
    let _connection = greeted(&address, 1);

    let started = Instant::now();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.finished()));

    // Nobody asked it to stop, so it would have gone on for ever.
    let took = started.elapsed();
    assert!(
        outcome.is_err() && took < PATIENCE / 2,
        "the panic went unnoticed for {took:?}"
    );
}
