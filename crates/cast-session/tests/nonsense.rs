//! Clients that say what no program of ours would. What one of them says is
//! its own end at the worst, and never that of the host.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::Codec;
use cast_identity::{Guests, Rights};
use cast_input::backend::synthetic::SyntheticInjector;
use cast_proto::{Message, PROTOCOL_VERSION, Pairing};
use cast_transport::backend::loopback::{LoopbackAddress, listen};
use cast_transport::{Connection, Delivery, Received};

use crate::common::serving::{Door, Factory, ServingHost, client};
use crate::common::{PATIENCE, SIZE, next_message, synthetic_capturer};

const ROOMY: NonZeroUsize = NonZeroUsize::new(16_384).unwrap();

/// A client that the host knows, and which controls it.
const FRIEND: u8 = 1;
const STRANGER: u8 = 20;

/// Numbers that look random and are the same each time (`SplitMix64`).
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A byte, which is often one of the ends of what a field holds.
    fn byte(&mut self) -> u8 {
        let [which, byte, ..] = self.next().to_le_bytes();
        [0x00, 0xFF, 0x80, 0x7F, 0x01]
            .get(usize::from(which % 16))
            .copied()
            .unwrap_or(byte)
    }

    /// A message that a client may send once it has greeted, with anything
    /// in it.
    fn message(&mut self) -> Message {
        // The tags of the protocol, and the length of what comes after.
        const KINDS: [(u8, usize); 12] = [
            (0x03, 0),
            (0x04, 8),
            (0x06, 2),
            (0x07, 8),
            (0x09, 4),
            (0x0A, 4),
            (0x0B, 2),
            (0x0C, 2),
            (0x0D, 0),
            (0x0E, 8),
            (0x14, 13),
            (0x15, 1),
        ];
        loop {
            let (tag, len) = KINDS[usize::from(self.next().to_le_bytes()[0]) % KINDS.len()];
            let mut bytes = vec![tag];
            bytes.extend((0..len).map(|_| self.byte()));
            // A field of many bytes is seldom at its end by chance.
            if self.byte() == 0xFF {
                bytes[1..].fill(0xFF);
            }
            if let Ok(message) = Message::decode(bytes) {
                return message;
            }
        }
    }
}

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

struct Host {
    door: Door,
    serving: ServingHost,
    address: LoopbackAddress,
}

impl Host {
    fn serving() -> Self {
        let desktop = SyntheticInjector::default();
        let factory: Arc<Factory> = Factory::controlling(desktop, || {
            Ok(Box::new(Display(Box::new(synthetic_capturer(None)))))
        });
        let door = Door::of(client(0), vec![client(FRIEND)]);
        let (listener, address) = listen(ROOMY);
        Self {
            serving: ServingHost::behind(&door, listener, &factory),
            door,
            address,
        }
    }

    /// Connects as client `number` and greets.
    fn greeted(&self, number: u8, codecs: &[Codec]) -> Connection {
        let mut connection = self.address.connect(client(number));
        let codecs = codecs.to_vec();
        let version = PROTOCOL_VERSION;
        say(
            &mut connection,
            Message::Hello {
                version,
                codecs,
                window: None,
            }
            .encode(),
        );
        connection
    }

    /// Checks that a client is served as ever: it is heard, and answered.
    fn serves_on(self) {
        let mut friend = self.greeted(FRIEND, &[Codec::Raw]);
        let asked = Duration::from_micros(1);
        say(&mut friend, Message::Ping { asked }.encode());
        while !matches!(next_message(&mut friend), Some(Message::Pong { .. })) {}
        drop(friend);
        self.serving.stopped();
    }
}

/// Sends `bytes` to a host that may have hung up by now.
fn say(connection: &mut Connection, bytes: Vec<u8>) {
    let _ = connection.sender.send(Delivery::Reliable, bytes);
}

#[test]
fn a_client_that_controls_the_host_may_say_anything_and_is_served_on() {
    let mut numbers = Numbers(1);
    let host = Host::serving();
    for _ in 0..20 {
        let mut client = host.greeted(FRIEND, &[Codec::Raw]);
        for _ in 0..500 {
            say(&mut client, numbers.message().encode());
        }
        // What it said was all heard, and none of it was too much.
        let asked = Duration::from_micros(0x0123_4567);
        say(&mut client, Message::Ping { asked }.encode());
        loop {
            match next_message(&mut client) {
                Some(Message::Pong {
                    asked: answered, ..
                }) if answered == asked => break,
                Some(Message::Refused(why)) => panic!("it was refused: {why:?}"),
                Some(_) => {}
                None => panic!("the host closed the connection"),
            }
        }
    }
    host.serves_on();
}

/// Waits until the host has nothing more to say to `client`: it hung up, or
/// said why it will.
fn heard_out(client: &mut Connection) {
    let deadline = Instant::now() + PATIENCE;
    while let Ok(Received::Message(said, _)) = client.receiver.recv(PATIENCE) {
        assert!(Instant::now() < deadline, "the host never lets go");
        if matches!(Message::decode(said), Ok(Message::Refused(_))) {
            return;
        }
    }
}

#[test]
fn a_host_outlives_whatever_is_said_to_it_out_of_turn() {
    let mut numbers = Numbers(2);
    let host = Host::serving();
    let guests = &host.door.guests;
    for time in 0..300 {
        // Anew each time: a proof that is wrong is a guess at the code.
        let lasting = Guests::CODE_LIFETIME;
        guests.invite(Rights::Watch, None, lasting).unwrap();
        // Before a greeting, in the place of a step of a pairing, and while
        // it is streamed to.
        let mut client = match time % 3 {
            0 => host.address.connect(client(STRANGER)),
            1 => host.greeted(STRANGER, &[]),
            _ => host.greeted(FRIEND, &[Codec::Raw]),
        };
        if time % 3 == 1 {
            let share = std::array::from_fn(|_| numbers.byte());
            say(
                &mut client,
                Message::Pairing(Pairing::Share(share)).encode(),
            );
        }
        for _ in 0..10 {
            let tags = [0x01, 0x02, 0x11, 0x30, 0x31, 0x32, numbers.byte()];
            let tag = tags[usize::from(numbers.byte() % 7)];
            let len = [0, 7, 32, 33, 60][usize::from(numbers.byte() % 5)];
            let rest = (0..len).map(|_| numbers.byte());
            say(&mut client, std::iter::once(tag).chain(rest).collect());
        }
        heard_out(&mut client);
    }
    host.serves_on();
}
