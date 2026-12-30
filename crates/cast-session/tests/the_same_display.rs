//! A window that is back after its connection was lost, and the display that
//! its user had turned to.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::{Codec, Input, Size};
use cast_input::backend::synthetic::SyntheticInjector;
use cast_proto::{Message, PROTOCOL_VERSION, Refusal, Window};
use cast_transport::backend::loopback::{LoopbackAddress, listen};
use cast_transport::{Connection, Delivery};

use crate::common::serving::{Factory, ServingHost, client};
use crate::common::{PATIENCE, next_message, synthetic_capturer};

const ROOMY: NonZeroUsize = NonZeroUsize::new(4_096).unwrap();

/// The displays of the machine. The first one is what its user has chosen.
const DISPLAYS: [&str; 2] = ["left", "right"];

/// For each source that was opened, the displays of which it gave a picture, in
/// order.
type Seen = Arc<Mutex<Vec<Vec<&'static str>>>>;

/// Shows one of the [`DISPLAYS`], until the card is lost.
struct Machine {
    pictures: Box<dyn Capturer>,
    shown: usize,
    seen: Seen,
    is_card_lost: Arc<AtomicBool>,
}

impl Capturer for Machine {
    fn epoch(&self) -> Instant {
        self.pictures.epoch()
    }

    fn region(&self) -> Option<Region> {
        let size = Size::new(1_920, 1_080);
        let x = if self.shown == 0 { 0 } else { 1_920 };
        Some(Region { x, y: 0, size })
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        if self.is_card_lost.swap(false, Ordering::SeqCst) {
            return Err(CaptureError::CardLost("the driver starts anew".into()));
        }
        let captured = self.pictures.next_frame(timeout)?;
        if matches!(captured, Captured::Frame(_)) {
            let mut seen = self.seen.lock().unwrap();
            let of_this_one = seen.last_mut().unwrap();
            if of_this_one.last() != Some(&DISPLAYS[self.shown]) {
                of_this_one.push(DISPLAYS[self.shown]);
            }
        }
        Ok(captured)
    }

    fn show_next_display(&mut self) {
        self.shown = (self.shown + 1) % DISPLAYS.len();
    }

    fn display(&self) -> Option<String> {
        Some(DISPLAYS[self.shown].to_owned())
    }

    fn show_display(&mut self, id: &str) {
        self.shown = DISPLAYS.iter().position(|display| *display == id).unwrap();
    }
}

/// A host of two displays, which every client may control.
struct Setting {
    host: ServingHost,
    address: LoopbackAddress,
    seen: Seen,
    is_card_lost: Arc<AtomicBool>,
}

impl Setting {
    fn serving() -> Self {
        let (seen, is_card_lost) = (Seen::default(), Arc::<AtomicBool>::default());
        let factory = Factory::controlling(SyntheticInjector::default(), {
            let (seen, is_card_lost) = (Arc::clone(&seen), Arc::clone(&is_card_lost));
            move || {
                seen.lock().unwrap().push(Vec::new());
                Ok(Box::new(Machine {
                    pictures: Box::new(synthetic_capturer(None)),
                    shown: 0,
                    seen: Arc::clone(&seen),
                    is_card_lost: Arc::clone(&is_card_lost),
                }))
            }
        });
        let (listener, address) = listen(ROOMY);
        Self {
            host: ServingHost::on(listener, &factory),
            address,
            seen,
            is_card_lost,
        }
    }

    /// Has the window numbered `number` connect, which is older each time.
    fn window(&self, number: u64) -> Connection {
        let mut connection = self.address.connect(client(1));
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: vec![Codec::Raw],
            window: Some(Window {
                number,
                age: Duration::ZERO,
            }),
        };
        say(&mut connection, &hello);
        connection
    }

    /// Reads what comes by `connection` until all that was seen is `expected`.
    fn has_shown(&self, connection: &mut Connection, expected: &[&[&str]]) {
        let deadline = Instant::now() + PATIENCE;
        while *self.seen.lock().unwrap() != expected {
            let seen = self.seen.lock().unwrap().clone();
            assert!(Instant::now() < deadline, "it has shown {seen:?}");
            let came = next_message(connection);
            assert!(
                !matches!(came, None | Some(Message::Refused(_))),
                "{came:?}"
            );
        }
    }
}

fn say(peer: &mut Connection, message: &Message) {
    let sender = &mut peer.sender;
    sender.send(Delivery::Reliable, message.encode()).unwrap();
}

#[test]
fn a_window_that_is_back_sees_the_display_that_it_had_turned_to_and_a_new_one_the_chosen_one() {
    let setting = Setting::serving();
    let mut window = setting.window(7);
    setting.has_shown(&mut window, &[&["left"]]);
    say(&mut window, &Message::Input(Input::NextDisplay));
    setting.has_shown(&mut window, &[&["left", "right"]]);

    drop(window);
    let mut window = setting.window(7);
    setting.has_shown(&mut window, &[&["left", "right"], &["right"]]);

    // Another one of the same user.
    drop(window);
    let mut window = setting.window(8);
    let expected: &[&[&str]] = &[&["left", "right"], &["right"], &["left"]];
    setting.has_shown(&mut window, expected);
    drop(window);
    setting.host.stopped();
}

#[test]
fn a_host_whose_card_was_lost_shows_the_display_that_was_shown() {
    let setting = Setting::serving();
    let mut window = setting.window(7);
    say(&mut window, &Message::Input(Input::NextDisplay));
    let deadline = Instant::now() + PATIENCE;
    while setting
        .seen
        .lock()
        .unwrap()
        .last()
        .and_then(|seen| seen.last())
        != Some(&"right")
    {
        assert!(Instant::now() < deadline);
        next_message(&mut window);
    }

    setting.is_card_lost.store(true, Ordering::SeqCst);
    let why = loop {
        match next_message(&mut window) {
            Some(Message::Refused(why)) => break why,
            None => panic!("the client was not told"),
            Some(_) => assert!(Instant::now() < deadline),
        }
    };
    assert_eq!(why, Refusal::ScreenLost);
    setting.seen.lock().unwrap().clear();
    let mut window = setting.window(7);

    setting.has_shown(&mut window, &[&["right"]]);
    drop(window);
    setting.host.stopped();
}
