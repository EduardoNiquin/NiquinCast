//! A client that is forgotten while its connection goes over from one way to
//! another: neither way lets it stay.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::{Button, Codec, Input, Place, Switch};
use cast_identity::{Guests, Identity, Parties, Rights};
use cast_input::Action;
use cast_input::backend::synthetic::SyntheticInjector;
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_session::pair;
use cast_transport::{Connection, Delivery, MessageReceiver, MessageSender, Received};

use crate::common::links::Links;
use crate::common::serving::{Door, Factory, ServingHost};
use crate::common::{PATIENCE, SIZE, eventually, next_message, synthetic_capturer};

const HELD: Switch = Switch::Button(Button::Left);

/// What a client may still do once it was forgotten: the host looks twice a
/// second, and a machine of CI may be slow.
const SOON: Duration = Duration::from_millis(1_500);

/// How long the connection of one that does not leave may last. The host ends
/// it after three seconds and a half.
const A_FEW_SECONDS: Duration = Duration::from_millis(5_500);

/// Longer than a client waits before it looks for a path again.
const ANOTHER_SEARCH: Duration = Duration::from_millis(2_500);

/// A test pattern that is a part of the desktop.
struct Display(Box<dyn Capturer>);

impl Capturer for Display {
    fn epoch(&self) -> Instant {
        self.0.epoch()
    }

    fn region(&self) -> Option<Region> {
        Some(Region {
            x: 0,
            y: 0,
            size: SIZE,
        })
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.0.next_frame(timeout)
    }
}

/// A host, and a client that may control it by either of two links.
struct Host {
    desktop: SyntheticInjector,
    door: Door,
    serving: ServingHost,
    links: Links,
    client: Identity,
}

impl Host {
    fn serving() -> Self {
        let [identity, client] = [(); 2].map(|()| Identity::generate().unwrap());
        let door = Door::of(identity.fingerprint(), Vec::new());
        let guests = Arc::clone(&door.guests);
        let is_known = move |client| guests.admits(client).is_some();
        let (listener, links) = Links::to_a_host(&identity, is_known);
        let desktop = SyntheticInjector::default();
        let factory = Factory::controlling(desktop.clone(), || {
            Ok(Box::new(Display(Box::new(synthetic_capturer(None)))))
        });
        let host = Self {
            serving: ServingHost::behind(&door, listener, &factory),
            desktop,
            door,
            links,
            client,
        };
        let code = host
            .door
            .guests
            .invite(Rights::Control, None, Guests::CODE_LIFETIME);
        let parties = Parties {
            client: host.client.fingerprint(),
            host: identity.fingerprint(),
        };
        pair(host.links.connect(&host.client), &parties, &code.unwrap()).unwrap();
        host
    }

    /// Has the client hold a button down, over the direct path.
    fn controlled(&self) -> StubbornClient {
        let mut connection = self.links.connect(&self.client);
        greet(&mut connection);
        let before = self.links.carried_by_the_path();
        let client = StubbornClient::over(connection);
        assert!(eventually(|| self.is_held()), "the client has no control");
        assert!(
            eventually(|| self.links.carried_by_the_path() > before + 50_000),
            "no direct path was found"
        );
        client
    }

    fn is_held(&self) -> bool {
        self.desktop.actions().contains(&Action::Press(HELD))
    }

    /// Waits until the stream goes on by the first way.
    fn goes_by_the_first_way(&self) {
        let before = self.links.carried_by_the_first_way();
        let goes = eventually(|| self.links.carried_by_the_first_way() > before + 50_000);
        assert!(goes, "the stream did not go on");
    }

    /// Forgets the client, and checks that `stubborn` is soon rid of its
    /// control and then of its connection, and that no way brings it back.
    fn forgets(&self, stubborn: StubbornClient) {
        let forgotten = Instant::now();
        let who = self.client.fingerprint().to_string();
        self.door.known().forget(&who).unwrap();

        let let_go = Action::Release(HELD);
        assert!(eventually(|| self.desktop.actions().contains(&let_go)));
        let held_for = forgotten.elapsed();
        assert!(held_for < SOON, "it had control for {held_for:?}");
        let (refusals, gone) = stubborn.gone();
        let stayed_for = gone - forgotten;
        assert!(stayed_for < A_FEW_SECONDS, "it stayed for {stayed_for:?}");
        assert_eq!(refusals, [Refusal::Unpaired]);

        self.links.mend_the_path();
        let before = self.links.carried_by_the_path();
        thread::sleep(ANOTHER_SEARCH);
        assert_eq!(self.links.carried_by_the_path(), before, "a path opened");
        assert_eq!(self.desktop.actions().last(), Some(&let_go));
        let mut again = self.links.connect(&self.client);
        assert!(matches!(
            next_message(&mut again),
            Some(Message::Hello { .. })
        ));
        let answer = next_message(&mut again);
        assert_eq!(answer, Some(Message::Refused(Refusal::Unpaired)));
        assert_eq!(self.links.carried_by_the_path(), before, "a path opened");
    }
}

fn greet(connection: &mut Connection) {
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    let sender = &mut connection.sender;
    sender.send(Delivery::Reliable, hello.encode()).unwrap();
    let greeting = next_message(connection);
    assert!(matches!(greeting, Some(Message::Hello { .. })));
}

/// A client that holds a button down, moves all the time, and does not leave
/// when it is told to.
struct StubbornClient {
    reading: JoinHandle<Vec<Refusal>>,
    acting: JoinHandle<Instant>,
}

impl StubbornClient {
    fn over(connection: Connection) -> Self {
        let Connection {
            sender, receiver, ..
        } = connection;
        Self {
            reading: thread::spawn(move || Self::read(receiver)),
            acting: thread::spawn(move || Self::act(sender)),
        }
    }

    /// Hears its host out, and returns what it was refused for.
    fn read(mut receiver: Box<dyn MessageReceiver>) -> Vec<Refusal> {
        let mut refusals = Vec::new();
        while let Ok(Received::Message(message, _)) = receiver.recv(PATIENCE) {
            if let Ok(Message::Refused(why)) = Message::decode(message) {
                refusals.push(why);
            }
        }
        refusals
    }

    /// Returns when the connection was over.
    fn act(mut sender: Box<dyn MessageSender>) -> Instant {
        let mut send = |input| {
            let message = Message::Input(input).encode();
            sender.send(Delivery::Reliable, message).is_ok()
        };
        send(Input::Down(HELD));
        while send(Input::Pointer(Place { x: 1, y: 1 })) {
            thread::sleep(Duration::from_millis(5));
        }
        Instant::now()
    }

    /// Waits until it is gone. Returns what it was refused for, and when its
    /// connection was over.
    fn gone(self) -> (Vec<Refusal>, Instant) {
        (self.reading.join().unwrap(), self.acting.join().unwrap())
    }
}

#[test]
fn a_client_that_is_forgotten_while_its_direct_path_is_dead_does_not_stay() {
    let host = Host::serving();
    let client = host.controlled();
    host.links.cut_the_path();
    host.goes_by_the_first_way();

    host.forgets(client);

    host.serving.stopped();
}

#[test]
fn a_client_that_is_forgotten_while_its_direct_path_dies_does_not_stay() {
    let host = Host::serving();
    let client = host.controlled();
    host.links.cut_the_path();

    host.forgets(client);

    host.serving.stopped();
}

#[test]
fn a_client_that_is_forgotten_while_another_path_opens_does_not_stay() {
    let host = Host::serving();
    let client = host.controlled();
    host.links.cut_the_path();
    host.goes_by_the_first_way();
    let before = host.links.carried_by_the_path();
    host.links.mend_the_path();
    // The first check of a search.
    let looked_for = eventually(|| host.links.carried_by_the_path() > before);
    assert!(looked_for, "no path was looked for");

    host.forgets(client);

    host.serving.stopped();
}
