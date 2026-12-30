//! A host that serves whoever comes, for the tests of who is let in.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_codec::backend::raw::RawEncoder;
use cast_frame::Codec;
use cast_identity::{Fingerprint, Guests, Identity, KnownClients, Parties, Rights};
use cast_input::backend::synthetic::{SyntheticGamepads, SyntheticInjector};
use cast_input::{Gamepads, Injector};
use cast_session::{
    ClientPipeline, HostStages, OpenError, Place, StageFactory, StopSignal, pair, serve,
};
use cast_transport::Listener;
use cast_transport::backend::quic;

use super::{Background, in_background, synthetic_capturer};

/// The client numbered `number`.
pub(crate) fn client(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

/// What a [`Factory`] opens as the source of a stream.
type Open = dyn Fn() -> Result<Box<dyn Capturer>, OpenError> + Send + Sync;

/// Opens the sources its test wants, and keeps count of them.
pub(crate) struct Factory {
    open: Box<Open>,
    /// What every client controls, if any does.
    desktop: Option<SyntheticInjector>,
    opened_for: Mutex<Vec<Fingerprint>>,
    alive: Arc<AtomicUsize>,
    most_alive: AtomicUsize,
}

impl Factory {
    pub(crate) fn opening(
        open: impl Fn() -> Result<Box<dyn Capturer>, OpenError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self::new(open, None))
    }

    /// Lets every client control `desktop`, if `open` shows part of one, and
    /// plug gamepads into it.
    pub(crate) fn controlling(
        desktop: SyntheticInjector,
        open: impl Fn() -> Result<Box<dyn Capturer>, OpenError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self::new(open, Some(desktop)))
    }

    fn new(
        open: impl Fn() -> Result<Box<dyn Capturer>, OpenError> + Send + Sync + 'static,
        desktop: Option<SyntheticInjector>,
    ) -> Self {
        Self {
            open: Box::new(open),
            desktop,
            opened_for: Mutex::default(),
            alive: Arc::default(),
            most_alive: AtomicUsize::new(0),
        }
    }

    /// Opens a test pattern without an end.
    pub(crate) fn of_a_test_pattern() -> Arc<Self> {
        Self::opening(|| Ok(Box::new(synthetic_capturer(None))))
    }

    /// The clients that something was opened for, or tried to be.
    pub(crate) fn opened_for(&self) -> Vec<Fingerprint> {
        self.opened_for.lock().unwrap().clone()
    }

    /// The most sources there were at once.
    pub(crate) fn most_alive(&self) -> usize {
        self.most_alive.load(Ordering::SeqCst)
    }
}

impl StageFactory for Factory {
    fn codecs(&self) -> Vec<Codec> {
        vec![Codec::Raw]
    }

    fn open(&self, client: Fingerprint, _may: Rights) -> Result<HostStages, OpenError> {
        self.opened_for.lock().unwrap().push(client);
        let capturer = (self.open)()?;
        let alive = self.alive.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_alive.fetch_max(alive, Ordering::SeqCst);
        Ok(HostStages {
            capturer: Box::new(Counted {
                inner: capturer,
                alive: Arc::clone(&self.alive),
            }),
            encoders: vec![Box::new(RawEncoder)],
            injector: self
                .desktop
                .clone()
                .map(|desktop| Box::new(desktop) as Box<dyn Injector>),
            gamepads: self
                .desktop
                .is_some()
                .then(|| Box::new(SyntheticGamepads::default()) as Box<dyn Gamepads>),
            sound: None,
        })
    }
}

/// A source that is counted for as long as it lives.
struct Counted {
    inner: Box<dyn Capturer>,
    alive: Arc<AtomicUsize>,
}

impl Capturer for Counted {
    fn epoch(&self) -> Instant {
        self.inner.epoch()
    }

    fn region(&self) -> Option<Region> {
        self.inner.region()
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.inner.next_frame(timeout)
    }

    fn show_next_display(&mut self) {
        self.inner.show_next_display();
    }

    fn display(&self) -> Option<String> {
        self.inner.display()
    }

    fn show_display(&mut self, id: &str) {
        self.inner.show_display(id);
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Who comes in to a host, and what it keeps of them in a directory of its
/// own.
pub(crate) struct Door {
    pub(crate) guests: Arc<Guests>,
    directory: tempfile::TempDir,
}

impl Door {
    /// Of the host that proves `host`, open to `named` and to nobody else.
    pub(crate) fn of(host: Fingerprint, named: Vec<Fingerprint>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownClients::in_directory(directory.path());
        Self {
            guests: Arc::new(Guests::new(host, known, named)),
            directory,
        }
    }

    /// Pairs with a client over a code, as on a network that both are in: the
    /// host serves at `address`.
    pub(crate) fn paired_at(&self, address: SocketAddr) -> Identity {
        let client = Identity::generate().unwrap();
        let code = self
            .guests
            .invite(Rights::Watch, None, Guests::CODE_LIFETIME);
        let limits = ClientPipeline::RECEIVE_LIMITS;
        let (connection, host) = quic::meet([address], &client, limits).unwrap();
        let parties = Parties {
            client: client.fingerprint(),
            host,
        };
        pair(connection, &parties, &code.unwrap()).unwrap();
        client
    }

    /// The clients that were paired, as another program finds them.
    pub(crate) fn known(&self) -> KnownClients {
        KnownClients::in_directory(self.directory.path())
    }

    /// Damages the list of the clients that were paired.
    pub(crate) fn damage(&self) {
        std::fs::write(self.directory.path().join("clients.json"), "{").unwrap();
    }
}

/// A host that serves on another thread. It is asked to stop when its test
/// lets go of it.
pub(crate) struct ServingHost {
    /// Who has the place for a stream, and how that gets there.
    pub(crate) place: Arc<Place>,
    stop: StopSignal,
    run: Option<Background<()>>,
}

impl ServingHost {
    /// Serves the clients numbered from 1 to 12, and nobody else.
    pub(crate) fn on(listener: impl Listener + 'static, factory: &Arc<Factory>) -> Self {
        let door = Door::of(client(0), (1..=12).map(client).collect());
        Self::behind(&door, listener, factory)
    }

    /// Serves those that `door` is open to.
    pub(crate) fn behind(
        door: &Door,
        mut listener: impl Listener + 'static,
        factory: &Arc<Factory>,
    ) -> Self {
        let guests = Arc::clone(&door.guests);
        let (place, stop) = (Arc::new(Place::default()), StopSignal::new());
        let run = in_background({
            let (place, stop) = (Arc::clone(&place), stop.clone());
            let factory: Arc<dyn StageFactory> = Arc::<Factory>::clone(factory);
            move || serve(&mut listener, &guests, &factory, &place, &stop)
        });
        Self {
            place,
            stop,
            run: Some(run),
        }
    }

    /// Asks the host to stop, without waiting until it has.
    pub(crate) fn ask_to_stop(&self) {
        self.stop.request();
    }

    /// Waits for the host to have stopped, which it was asked to.
    pub(crate) fn finished(mut self) {
        self.run.take().unwrap().finished();
    }

    /// Stops the host, which must end.
    pub(crate) fn stopped(self) {
        self.ask_to_stop();
        self.finished();
    }
}

impl Drop for ServingHost {
    fn drop(&mut self) {
        self.stop.request();
    }
}
