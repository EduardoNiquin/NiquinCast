//! Clients that have to leave and take their time: they read what they are
//! sent a little at a time, so that the host waits for them again and again.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::{Button, Codec, Input, Place, Switch};
use cast_identity::{Fingerprint, Guests, Identity, Parties, Rights};
use cast_input::Action;
use cast_input::backend::synthetic::SyntheticInjector;
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_session::{ClientPipeline, HostPipeline, pair};
use cast_transport::backend::loopback::listen;
use cast_transport::backend::quic::{self, QuicListener};
use cast_transport::{Connection, Delivery, MessageReceiver, MessageSender, ReceiveLimits};

use crate::common::serving::{Door, Factory, ServingHost, client};
use crate::common::{PATIENCE, SIZE, eventually, next_message, synthetic_capturer};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// What a client may still do once it was forgotten: the host looks twice a
/// second, and a machine of CI may be slow.
const SOON: Duration = Duration::from_millis(1_500);

/// How long it may keep its connection, and its place from another one.
const A_FEW_SECONDS: Duration = Duration::from_millis(5_500);

/// Questions that a host answers more slowly than a client asks them, and
/// that leave room for it to be heard meanwhile.
const QUESTIONS: usize = 90;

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

fn factory(desktop: &SyntheticInjector) -> Arc<Factory> {
    Factory::controlling(desktop.clone(), || {
        Ok(Box::new(Display(Box::new(synthetic_capturer(None)))))
    })
}

fn send(sender: &mut dyn MessageSender, message: &Message) -> bool {
    sender.send(Delivery::Reliable, message.encode()).is_ok()
}

fn greet(connection: &mut Connection) {
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    assert!(send(connection.sender.as_mut(), &hello));
    let greeting = next_message(connection);
    assert!(matches!(greeting, Some(Message::Hello { .. })));
}

/// A host over a real network connection, one client that may control it and
/// one that may come after it.
struct Host {
    desktop: SyntheticInjector,
    door: Door,
    serving: ServingHost,
    address: SocketAddr,
    fingerprint: Fingerprint,
    controlling: Identity,
    next: Identity,
}

impl Host {
    fn serving() -> Self {
        let [identity, controlling, next] = [(); 3].map(|()| Identity::generate().unwrap());
        let desktop = SyntheticInjector::default();
        let door = Door::of(identity.fingerprint(), vec![next.fingerprint()]);
        let limits = HostPipeline::RECEIVE_LIMITS;
        let listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
        let host = Self {
            address: listener.local_address(),
            serving: ServingHost::behind(&door, listener, &factory(&desktop)),
            desktop,
            door,
            fingerprint: identity.fingerprint(),
            controlling,
            next,
        };
        host.pair_to(Rights::Control);
        host
    }

    /// Pairs the client that controls this host to do what `may` says.
    fn pair_to(&self, may: Rights) {
        let guests = &self.door.guests;
        let code = guests.invite(may, None, Guests::CODE_LIFETIME).unwrap();
        let parties = Parties {
            client: self.controlling.fingerprint(),
            host: self.fingerprint,
        };
        let connection = self.connect(&self.controlling, ClientPipeline::RECEIVE_LIMITS);
        pair(connection, &parties, &code).unwrap();
    }

    fn connect(&self, client: &Identity, limits: ReceiveLimits) -> Connection {
        quic::connect([self.address], self.fingerprint, client, limits).unwrap()
    }

    /// Has the client control this host, which waits for it from then on.
    fn controlled_by_a_slow_client(&self) -> SlowClient {
        // Room for a few answers and no more.
        let limits = ReceiveLimits {
            reliable: 512,
            ..ClientPipeline::RECEIVE_LIMITS
        };
        let mut connection = self.connect(&self.controlling, limits);
        greet(&mut connection);
        let client = SlowClient::over(connection);
        let button = Action::Press(Switch::Button(Button::Left));
        assert!(eventually(|| self.desktop.actions().contains(&button)));
        // By now the host is far behind with its answers.
        thread::sleep(Duration::from_secs(1));
        assert!(!client.is_gone(), "the client did not stay");
        client
    }

    /// Checks that the desktop is let go of soon after `since` and that
    /// nothing is done on it from then on until `client` is gone, which is
    /// a few seconds later at most.
    fn is_rid_of(&self, client: SlowClient, since: Instant) {
        let let_go = Action::Release(Switch::Button(Button::Left));
        assert!(eventually(|| self.desktop.actions().contains(&let_go)));
        let held_for = since.elapsed();
        assert!(held_for < SOON, "it had control for {held_for:?}");
        assert_eq!(self.desktop.actions().last(), Some(&let_go));

        assert!(eventually(|| client.is_gone()), "it was never hung up on");
        let stayed_for = since.elapsed();
        assert!(stayed_for < A_FEW_SECONDS, "it stayed for {stayed_for:?}");
        assert_eq!(self.desktop.actions().last(), Some(&let_go));
        client.finished();
    }

    /// Checks that another client is streamed to a few seconds after `since`.
    fn has_its_place_free(&self, since: Instant) {
        let limits = ClientPipeline::RECEIVE_LIMITS;
        let streamed = eventually(|| {
            let mut next = self.connect(&self.next, limits);
            greet(&mut next);
            !matches!(next_message(&mut next), Some(Message::Refused(_)))
        });
        let taken_for = since.elapsed();
        assert!(streamed, "another client never came in");
        assert!(taken_for < A_FEW_SECONDS, "it waited for {taken_for:?}");
    }
}

/// A client whose user never rests, that asks more than it hears the answers
/// of, and that reads just enough for the host not to give up on it.
struct SlowClient {
    over: Arc<AtomicBool>,
    reading: JoinHandle<()>,
    acting: JoinHandle<()>,
}

impl SlowClient {
    fn over(connection: Connection) -> Self {
        let Connection {
            sender, receiver, ..
        } = connection;
        let over = Arc::new(AtomicBool::new(false));
        Self {
            reading: thread::spawn({
                let over = Arc::clone(&over);
                move || Self::read(receiver, &over)
            }),
            acting: thread::spawn({
                let over = Arc::clone(&over);
                move || {
                    Self::act(sender);
                    over.store(true, Ordering::SeqCst);
                }
            }),
            over,
        }
    }

    /// A message now and then, until the connection is over.
    fn read(mut receiver: Box<dyn MessageReceiver>, over: &AtomicBool) {
        while !over.load(Ordering::SeqCst) {
            let _ = receiver.recv(Duration::from_secs(1));
            thread::sleep(Duration::from_millis(400));
        }
    }

    /// Holds a button down and moves, until the connection is over.
    fn act(mut sender: Box<dyn MessageSender>) {
        let ping = Message::Ping {
            asked: Duration::ZERO,
        };
        for _ in 0..QUESTIONS {
            send(sender.as_mut(), &ping);
        }
        let button = Switch::Button(Button::Left);
        send(sender.as_mut(), &Message::Input(Input::Down(button)));
        let moved = Message::Input(Input::Pointer(Place { x: 1, y: 1 }));
        while send(sender.as_mut(), &moved) {
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_gone(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    fn finished(self) {
        self.acting.join().unwrap();
        self.reading.join().unwrap();
    }
}

#[test]
fn a_client_that_is_forgotten_is_soon_gone_however_slowly_it_reads() {
    let host = Host::serving();
    let slow = host.controlled_by_a_slow_client();

    let forgotten = Instant::now();
    let who = host.controlling.fingerprint().to_string();
    host.door.known().forget(&who).unwrap();

    host.is_rid_of(slow, forgotten);
    host.has_its_place_free(forgotten);
    host.serving.stopped();
}

#[test]
fn a_client_that_is_paired_again_to_watch_is_soon_gone_however_slowly_it_reads() {
    let host = Host::serving();
    let slow = host.controlled_by_a_slow_client();

    let paired = Instant::now();
    host.pair_to(Rights::Watch);

    host.is_rid_of(slow, paired);
    host.has_its_place_free(paired);
    host.serving.stopped();
}

#[test]
fn a_host_that_stops_is_soon_done_however_slowly_its_client_reads() {
    let host = Host::serving();
    let slow = host.controlled_by_a_slow_client();

    let stopped = Instant::now();
    host.serving.ask_to_stop();

    host.is_rid_of(slow, stopped);
    host.serving.finished();
    let took = stopped.elapsed();
    assert!(took < A_FEW_SECONDS, "it took {took:?}");
}

#[test]
fn a_client_that_reads_again_in_time_is_told_why_and_sent_no_other_picture() {
    const NEW: u8 = 20;
    let desktop = SyntheticInjector::default();
    let door = Door::of(client(0), Vec::new());
    // The host waits as soon as it has said this much that is not read.
    let (listener, address) = listen(NonZeroUsize::new(4).unwrap());
    let serving = ServingHost::behind(&door, listener, &factory(&desktop));
    let guests = &door.guests;
    let code = guests.invite(Rights::Control, None, PATIENCE).unwrap();
    let parties = Parties {
        client: client(NEW),
        host: client(0),
    };
    pair(address.connect(client(NEW)), &parties, &code).unwrap();
    let mut slow = address.connect(client(NEW));
    greet(&mut slow);
    let ping = Message::Ping {
        asked: Duration::ZERO,
    };
    let sender = slow.sender.as_mut();
    // Fewer than fit do not wait here: they are heard as they are said.
    for _ in 0..40 {
        assert!(send(sender, &ping));
    }
    let down = Input::Down(Switch::Button(Button::Left));
    assert!(send(sender, &Message::Input(down)));
    assert!(eventually(|| desktop.actions().len() == 1));

    door.known().forget(&client(NEW).to_string()).unwrap();
    assert!(
        eventually(|| desktop.actions().len() == 2),
        "it has control"
    );

    let mut said = Vec::new();
    let why = loop {
        match next_message(&mut slow) {
            Some(Message::Refused(why)) => break why,
            Some(message) => said.push(message),
            None => panic!("the host closed without a word"),
        }
    };
    assert_eq!(why, Refusal::Unpaired);
    let last = said.last();
    assert!(matches!(last, Some(Message::Pong { .. })), "got {last:?}");
    drop(slow);
    serving.stopped();
}

#[test]
fn a_client_that_reads_nothing_does_not_keep_a_host_from_stopping() {
    let factory = Factory::of_a_test_pattern();
    let (listener, address) = listen(NonZeroUsize::new(4).unwrap());
    let host = ServingHost::on(listener, &factory);
    let mut silent = address.connect(client(1));
    greet(&mut silent);
    assert!(eventually(|| !factory.opened_for().is_empty()));
    // Long enough for a host to send a frame although there is no room.
    thread::sleep(Duration::from_millis(2_500));

    let stopped = Instant::now();
    host.stopped();

    let took = stopped.elapsed();
    assert!(took < A_FEW_SECONDS, "it took {took:?}");
    drop(silent);
}
