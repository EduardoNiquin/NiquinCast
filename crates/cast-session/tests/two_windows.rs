//! Two windows of one machine, of which one had lost its connection.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cast_codec::backend::raw::RawDecoder;
use cast_core::trouble::Trouble;
use cast_impair::{Conditions, Relay, Way};
use cast_proto::Refusal;
use cast_session::{ClientPipeline, ClientSummary, HostPipeline, SessionError, StopSignal};
use cast_transport::backend::quic;
use cast_words::Language;

use crate::common::serving::{Door, Factory, ServingHost};
use crate::common::window::{Event, Watched};
use crate::common::{Background, eventually, in_background};

const LOCALHOST: ([u8; 4], u16) = ([127, 0, 0, 1], 0);

/// A window that shows the stream of a host, and comes back to it.
struct Shown {
    window: Watched,
    run: Background<Result<ClientSummary, SessionError>>,
}

impl Shown {
    fn pictures(&self) -> usize {
        let events = self.window.events().into_iter();
        events.filter(|event| *event == Event::Presented).count()
    }

    fn goes_on(&self) -> bool {
        let before = self.pictures();
        eventually(|| self.pictures() > before + 20)
    }

    fn close(self) -> Result<ClientSummary, SessionError> {
        self.window.closed.store(true, Ordering::Relaxed);
        self.run.finished()
    }
}

#[test]
fn a_window_that_is_back_leaves_the_stream_to_one_that_was_opened_later() {
    let host = cast_identity::Identity::generate().unwrap();
    let door = Door::of(host.fingerprint(), Vec::new());
    let limits = HostPipeline::RECEIVE_LIMITS;
    let listener = quic::QuicListener::bind(LOCALHOST.into(), &host, limits).unwrap();
    let address = listener.local_address();
    let factory = Factory::of_a_test_pattern();
    let serving = ServingHost::behind(&door, listener, &factory);
    let client = Arc::new(door.paired_at(address));
    let shown_by = |address: SocketAddr| {
        let (client, host) = (Arc::clone(&client), host.fingerprint());
        let window = Watched::default();
        let renderer = Box::new(window.window());
        let way = move || {
            let limits = ClientPipeline::RECEIVE_LIMITS;
            quic::connect([address], host, &client, limits)
        };
        let connection = way().unwrap();
        let run = in_background(move || {
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], renderer)
                .coming_back_by(move || Ok(way()?))
                .run(&StopSignal::new())
        });
        Shown { window, run }
    };
    let link = Conditions {
        bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
        delay: Duration::from_millis(1),
        queue_bytes: 1 << 20,
        loss: None,
    };
    let link = Relay::start(LOCALHOST.into(), address, link).unwrap();
    let words = Language::English.words();

    let first = shown_by(link.address());
    assert!(first.goes_on());
    for way in [Way::ToHost, Way::ToClient] {
        link.cut(way);
    }
    assert!(eventually(|| first.window.notices() == [words.stream.again]));
    // The user does not wait for it.
    let second = shown_by(address);
    assert!(second.goes_on());
    for way in [Way::ToHost, Way::ToClient] {
        link.mend(way);
    }

    let why = (words.trouble)(Trouble::Replaced);
    assert!(eventually(|| {
        let notices = first.window.notices();
        notices.last().is_some_and(|said| said == why)
    }));
    assert!(second.goes_on());
    assert_eq!(second.window.notices(), Vec::<String>::new());
    let ended = first.close();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Replaced))),
        "{ended:?}"
    );
    second.close().unwrap();
    serving.stopped();
}
