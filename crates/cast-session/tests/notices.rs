//! What the window of a client says while there is no picture to look at.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_codec::backend::raw::RawDecoder;
use cast_core::trouble::Trouble;
use cast_frame::{Codec, Frame};
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_session::{ClientPipeline, SessionError, StopSignal};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery, Received};
use cast_words::Language;

use crate::common::{
    PATIENCE, eventually, in_background, next_message, start_client, start_stoppable_client,
    video_message,
};

const ROOMY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// Time for a window to do what it must not.
const SETTLE: Duration = Duration::from_millis(200);

/// How long a picture may take before the user is told that it does.
const UNREMARKABLE: Duration = Duration::from_secs(1);

/// What happened to a window, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Presented,
    Controls(bool),
    Notice(String),
    Gone,
}

/// A window that a test looks at and closes.
#[derive(Clone, Default)]
struct Watched {
    events: Arc<Mutex<Vec<Event>>>,
    closed: Arc<AtomicBool>,
}

impl Watched {
    fn window(&self) -> Window {
        Window(self.clone())
    }

    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    fn notices(&self) -> Vec<String> {
        let events = self.events().into_iter();
        events
            .filter_map(|event| match event {
                Event::Notice(notice) => Some(notice),
                _ => None,
            })
            .collect()
    }

    fn is_gone(&self) -> bool {
        self.events().contains(&Event::Gone)
    }

    fn happened(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
}

struct Window(Watched);

impl Renderer for Window {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        self.0.happened(Event::Presented);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(if self.0.closed.load(Ordering::Relaxed) {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn notice(&mut self, notice: &str) -> Result<bool, RenderError> {
        self.0.happened(Event::Notice(notice.to_owned()));
        Ok(true)
    }

    fn controls_host(&mut self, controls: bool) {
        self.0.happened(Event::Controls(controls));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.0.happened(Event::Gone);
    }
}

fn say(peer: &mut Connection, message: &Message) {
    let sender = &mut peer.sender;
    sender.send(Delivery::Reliable, message.encode()).unwrap();
}

/// Greets the client at the other end of `host` as a host of `version`.
fn greet(host: &mut Connection, version: u16) {
    let codecs = vec![Codec::Raw];
    say(host, &Message::Hello { version, codecs });
    assert!(matches!(next_message(host), Some(Message::Hello { .. })));
}

/// Waits for the client to hang up on `host`.
fn hung_up(host: &mut Connection) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        match host.receiver.recv(SETTLE) {
            Ok(Received::Ended) | Err(_) => return true,
            Ok(_) => {}
        }
    }
    false
}

#[test]
fn a_client_that_is_refused_says_why_in_its_window_until_the_user_closes_it() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());
    greet(&mut host, PROTOCOL_VERSION);

    say(&mut host, &Message::Refused(Refusal::Busy));

    assert!(eventually(|| !watched.notices().is_empty()));
    // The host is not kept waiting for the user to have read it.
    assert!(hung_up(&mut host), "the client never hung up");
    std::thread::sleep(SETTLE);
    assert!(!watched.is_gone(), "the window vanished");
    watched.closed.store(true, Ordering::Relaxed);
    let ended = client.finished();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Busy))),
        "the client ended with {ended:?}"
    );
    let expected = (Language::English.words().trouble)(Trouble::Busy);
    assert_eq!(watched.notices(), [expected]);
}

#[test]
fn a_window_speaks_the_language_of_its_user() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let window = watched.window();
    let client = in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
            .speaking(Language::Spanish)
            .run(&StopSignal::new())
    });
    greet(&mut host, PROTOCOL_VERSION);
    let words = Language::Spanish.words();
    assert!(eventually(|| watched.notices() == [words.stream.waiting]));

    say(&mut host, &Message::Refused(Refusal::NoScreen));

    let why = (words.trouble)(Trouble::HostHasNoScreen);
    assert!(eventually(|| watched
        .notices()
        .last()
        .is_some_and(|said| said == why)));
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap_err();
}

#[test]
fn a_client_whose_user_hears_why_from_another_program_ends_at_once() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let window = watched.window();
    let client = in_background(move || {
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(window))
            .without_explaining()
            .run(&StopSignal::new())
    });
    greet(&mut host, PROTOCOL_VERSION);

    say(&mut host, &Message::Refused(Refusal::Busy));

    let ended = client.finished();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Busy))),
        "the client ended with {ended:?}"
    );
    assert_eq!(watched.events(), [Event::Gone]);
}

#[test]
fn a_client_of_another_version_than_its_host_says_so_in_its_window() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());

    greet(&mut host, PROTOCOL_VERSION + 1);

    assert!(eventually(|| !watched.notices().is_empty()));
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap_err();
    let notice = &watched.notices()[0];
    assert_eq!(
        notice,
        (Language::English.words().trouble)(Trouble::ThisIsOlder)
    );
}

#[test]
fn a_window_that_says_why_there_is_no_stream_goes_when_the_program_is_stopped() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let stop = StopSignal::new();
    let client = start_stoppable_client(connection, watched.window(), &stop);
    greet(&mut host, PROTOCOL_VERSION);
    say(&mut host, &Message::Refused(Refusal::NoScreen));
    assert!(eventually(|| !watched.notices().is_empty()));

    stop.request();

    client.finished().unwrap_err();
}

#[test]
fn a_client_that_is_replaced_gives_its_user_their_pointer_back_before_it_says_so() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());
    greet(&mut host, PROTOCOL_VERSION);
    say(&mut host, &Message::Control { allowed: true });
    assert!(eventually(|| watched.events() == [Event::Controls(true)]));

    say(&mut host, &Message::Refused(Refusal::Replaced));

    assert!(eventually(|| !watched.notices().is_empty()));
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap_err();
    let events = watched.events();
    assert!(
        matches!(
            events[..],
            [
                Event::Controls(true),
                Event::Controls(false),
                Event::Notice(_),
                Event::Gone
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_window_whose_stream_ends_for_another_reason_does_not_stay() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());
    greet(&mut host, PROTOCOL_VERSION);

    drop(host);

    client.finished().unwrap_err();
    assert_eq!(watched.events(), [Event::Gone]);
}

#[test]
fn a_client_whose_host_takes_long_to_show_its_screen_tells_its_user_once() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());
    let started = Instant::now();
    greet(&mut host, PROTOCOL_VERSION);

    assert!(eventually(|| !watched.notices().is_empty()));
    let took = started.elapsed();
    std::thread::sleep(SETTLE);
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, video_message(0)).unwrap();
    assert!(eventually(|| watched.events().contains(&Event::Presented)));
    host.sender.close().unwrap();
    client.finished().unwrap();

    assert!(took >= UNREMARKABLE, "the user was told after {took:?}");
    let events = watched.events();
    assert!(
        matches!(&events[..], [Event::Notice(said), Event::Presented, Event::Gone]
            if said.contains("allow it")),
        "{events:?}"
    );
}

#[test]
fn a_client_that_has_its_picture_says_nothing_however_long_the_next_one_takes() {
    let (mut host, connection) = loopback::pair(ROOMY);
    let watched = Watched::default();
    let client = start_client(connection, watched.window());
    greet(&mut host, PROTOCOL_VERSION);
    let sender = &mut host.sender;
    sender.send(Delivery::Unreliable, video_message(0)).unwrap();

    std::thread::sleep(UNREMARKABLE + SETTLE);
    host.sender.close().unwrap();
    client.finished().unwrap();

    assert_eq!(watched.events(), [Event::Presented, Event::Gone]);
}
