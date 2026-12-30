//! What strangers can write into the log of a host.
//!
//! In a file of its own: it looks at what the whole process logs.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use cast_frame::Codec;
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_transport::backend::loopback::{LoopbackAddress, listen};
use cast_transport::{Connection, Delivery};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::common::next_message;
use crate::common::serving::{Factory, ServingHost, client};

const ROOMY: NonZeroUsize = NonZeroUsize::new(4_096).unwrap();

/// How often each kind of stranger comes.
const TIMES: usize = 5;

/// What a host says once a second of a stream that runs, on a machine that
/// is slow enough for one to pass.
const REPORT: &str = "host stream";

/// Keeps the messages logged above `debug`.
#[derive(Clone, Default)]
struct Loud(Arc<Mutex<Vec<String>>>);

impl Loud {
    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl Subscriber for Loud {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        // The metrics are events too, and not for a person to read.
        *metadata.level() <= Level::INFO && metadata.target() != cast_core::metrics::TARGET
    }

    fn event(&self, event: &Event<'_>) {
        struct Said(String);
        impl Visit for Said {
            fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut said = Said(String::new());
        event.record(&mut said);
        if said.0 != REPORT {
            self.0.lock().unwrap().push(said.0);
        }
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

fn say(address: &LoopbackAddress, number: u8, message: Vec<u8>) -> Connection {
    let mut connection = address.connect(client(number));
    let sender = &mut connection.sender;
    sender.send(Delivery::Reliable, message).unwrap();
    connection
}

fn hello(version: u16, codecs: &[Codec]) -> Vec<u8> {
    let codecs = codecs.to_vec();
    Message::Hello {
        version,
        codecs,
        window: None,
    }
    .encode()
}

#[test]
fn a_stranger_that_is_not_streamed_to_leaves_nothing_in_the_log_that_is_read() {
    let log = Loud::default();
    tracing::subscriber::set_global_default(log.clone()).unwrap();
    let (listener, address) = listen(ROOMY);
    let host = ServingHost::on(listener, &Factory::of_a_test_pattern());

    for _ in 0..TIMES {
        // Those that hang up, before a greeting or after one that is none.
        drop(address.connect(client(1)));
        for greeting in [
            hello(PROTOCOL_VERSION - 1, &[]),
            hello(PROTOCOL_VERSION, &[Codec::Hevc]),
            Message::KeyframeRequest.encode(),
            b"GET / HTTP/1.1".to_vec(),
        ] {
            drop(say(&address, 1, greeting));
        }
        // One that the host does not know.
        let mut unknown = say(&address, 20, hello(PROTOCOL_VERSION, &[Codec::Raw]));
        next_message(&mut unknown);
        let why = next_message(&mut unknown);
        assert_eq!(why, Some(Message::Refused(Refusal::Unpaired)));
    }
    let mut served = say(&address, 2, hello(PROTOCOL_VERSION, &[Codec::Raw]));
    assert!(matches!(
        next_message(&mut served),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(next_message(&mut served), Some(Message::Video(_))));
    let before = log.said();
    // Those that find the host busy.
    for _ in 0..TIMES {
        let mut refused = say(&address, 1, hello(PROTOCOL_VERSION, &[Codec::Raw]));
        next_message(&mut refused);
        let why = next_message(&mut refused);
        assert_eq!(why, Some(Message::Refused(Refusal::Busy)));
    }
    let meanwhile = log.said();
    drop(served);
    host.stopped();

    // The one that was served is there, so the log was listened to.
    let of_a_client = ["serving a client", "host stream started"];
    assert_eq!(before, of_a_client);
    assert_eq!(meanwhile, Vec::<String>::new());
}
