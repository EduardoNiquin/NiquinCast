//! A client whose links to its host carry nothing for a while, and which takes
//! its stream up again. One that is passed on by a server is in `relayed.rs`.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cast_codec::backend::raw::RawDecoder;
use cast_core::trouble::Trouble;
use cast_identity::{Fingerprint, Identity};
use cast_proto::Refusal;
use cast_session::{ClientPipeline, ClientSummary, SessionError, StopSignal};
use cast_words::Language;

use crate::common::links::Links;
use crate::common::serving::{Door, Factory, ServingHost};
use crate::common::window::{Event, Watched};
use crate::common::{Background, eventually, in_background};

/// A host that streams to a client which looks for a direct path to it, and
/// comes back.
struct Setting {
    links: Arc<Links>,
    door: Door,
    factory: Arc<Factory>,
    serving: ServingHost,
    client: Fingerprint,
    window: Watched,
    run: Background<Result<ClientSummary, SessionError>>,
}

impl Setting {
    fn streaming() -> Self {
        let host = Identity::generate().unwrap();
        let door = Door::of(host.fingerprint(), Vec::new());
        let guests = Arc::clone(&door.guests);
        let is_known = move |client| guests.admits(client).is_some();
        let (listener, links) = Links::to_a_host(&host, is_known);
        let (links, address) = (Arc::new(links), listener.local_address());
        let factory = Factory::of_a_test_pattern();
        let serving = ServingHost::behind(&door, listener, &factory);
        let client = door.paired_at(address);
        let window = Watched::default();
        let setting = Self {
            links: Arc::clone(&links),
            door,
            factory,
            serving,
            client: client.fingerprint(),
            window: window.clone(),
            run: in_background(move || {
                let connection = links.try_to_connect(&client).unwrap();
                let window = Box::new(window.window());
                ClientPipeline::new(connection, vec![Box::new(RawDecoder)], window)
                    .coming_back_by(move || Ok(links.try_to_connect(&client)?))
                    .run(&StopSignal::new())
            }),
        };
        assert!(setting.goes_on(), "nothing is shown");
        setting
    }

    /// Whether the picture changes a few times more.
    fn goes_on(&self) -> bool {
        let before = self.shown();
        eventually(|| self.shown() > before + 20)
    }

    fn shown(&self) -> usize {
        let events = self.window.events().into_iter();
        events.filter(|event| *event == Event::Presented).count()
    }

    /// Cuts both links until the client has found out by the silence.
    fn is_cut_off(&self) {
        self.links.cut();
        let again = Language::English.words().stream.again;
        assert!(eventually(|| self.window.notices() == [again]));
    }
}

#[test]
fn a_client_whose_links_were_cut_for_a_while_goes_on_by_the_direct_path() {
    let setting = Setting::streaming();

    setting.is_cut_off();
    setting.links.mend();

    assert!(setting.goes_on(), "it did not come back");
    let before = setting.links.carried_by_the_path();
    assert!(setting.goes_on());
    assert!(setting.links.carried_by_the_path() > before);
    // Opened anew for it, by a host that looked up who it is.
    assert_eq!(setting.factory.opened_for(), [setting.client; 2]);
    assert_eq!(setting.factory.most_alive(), 1);
    setting.serving.stopped();
    setting.run.finished().unwrap();
}

#[test]
fn a_user_who_closes_the_window_while_nothing_comes_does_not_wait_for_the_host() {
    let setting = Setting::streaming();

    // Nobody knows yet that the connection is lost.
    setting.links.cut();
    let closed = Instant::now();
    setting.window.closed.store(true, Ordering::Relaxed);

    // They closed it, which is no failure.
    setting.run.finished().unwrap();
    let took = closed.elapsed();
    assert!(took < Duration::from_secs(4), "it took {took:?}");
    setting.serving.stopped();
}

#[test]
fn a_client_that_is_forgotten_while_it_is_cut_off_is_not_let_in_again() {
    let setting = Setting::streaming();

    setting.is_cut_off();
    let who = setting.client.to_string();
    setting.door.known().forget(&who).unwrap();
    setting.links.mend();

    let why = (Language::English.words().trouble)(Trouble::Unpaired);
    assert!(eventually(|| {
        let notices = setting.window.notices();
        notices.last().is_some_and(|said| said == why)
    }));
    setting.window.closed.store(true, Ordering::Relaxed);
    let ended = setting.run.finished();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Unpaired))),
        "{ended:?}"
    );
    assert_eq!(setting.factory.opened_for(), [setting.client]);
    setting.serving.stopped();
}
