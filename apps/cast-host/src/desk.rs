//! This host as the interface reaches it, while it runs.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cast_core::going::Going;
use cast_core::trouble::Trouble;
use cast_core::{app, paths};
use cast_identity::{Fingerprint, Guests, Rights};
use cast_local::HostOrder;
use cast_local::desk::{Attended, Desk};
use cast_rendezvous::{Presence, ShortName};
use cast_session::{Place, StopSignal};

use crate::awake::Awake;
use crate::controls::Controls;
use crate::sign::Sign;
use crate::stop::Stop;
use crate::trouble;

/// How long a server may take to be connected to and to give the host a name.
const NAMING: Duration = Duration::from_secs(5);

/// The desk of this host, if it has one, attended to until this is dropped.
pub(crate) struct Reachable {
    desk: Option<Arc<Desk>>,
    host: Arc<Host>,
    /// Raised when nobody is to be attended to any more.
    over: StopSignal,
    attending: Option<JoinHandle<()>>,
}

/// What of this host is attended to at its desk.
struct Host {
    place: Arc<Place>,
    controls: Arc<Controls>,
    stop: Arc<Stop>,
    /// What has it found through a server, if its user named one.
    presence: OnceLock<Presence>,
    /// Whether its icon is on the desktop, once that is known.
    has_icon: Mutex<Option<bool>>,
}

impl Reachable {
    /// Takes the desk of the hosts of this machine for this one, which runs by
    /// `order`, and attends to it. A host without one, because another has it
    /// or its files cannot be used, streams all the same.
    pub(crate) fn begin(
        order: HostOrder,
        guests: &Arc<Guests>,
        place: &Arc<Place>,
        controls: &Arc<Controls>,
        stop: &Arc<Stop>,
    ) -> Self {
        let host = Arc::new(Host {
            place: Arc::clone(place),
            controls: Arc::clone(controls),
            stop: Arc::clone(stop),
            presence: OnceLock::new(),
            has_icon: Mutex::default(),
        });
        let over = StopSignal::new();
        let desk = taken(order).map(Arc::new);
        let attending = desk.as_ref().and_then(|desk| {
            let desk = Arc::clone(desk);
            let guests = Arc::clone(guests);
            let host: Arc<dyn Attended> = Arc::<Host>::clone(&host);
            let over = over.clone();
            thread::Builder::new()
                .name("cast-desk".to_owned())
                .spawn(move || desk.attend(&guests, &host, || over.is_requested()))
                .inspect_err(|error| tracing::warn!(%error, "nobody attends to the interface"))
                .ok()
        });
        Self {
            desk,
            host,
            over,
            attending,
        }
    }

    /// Keeps `presence`, which has the host found through a server, and says
    /// from now on how it stands.
    pub(crate) fn is_found_by(&self, presence: Presence) {
        // There is one server.
        let _ = self.host.presence.set(presence);
    }

    /// What a client on another network asks for the host by, which has just
    /// invited somebody, if a server finds it.
    pub(crate) fn short_name(&self) -> Option<ShortName> {
        self.host.presence.get()?.name_within(NAMING)
    }

    /// Shows the user of this machine that the host lets its `guests` in, for
    /// as long as what is returned lives.
    pub(crate) fn sign(&self, guests: &Arc<Guests>) -> Sign {
        let host: Arc<dyn Attended> = Arc::<Host>::clone(&self.host);
        let told = Arc::clone(&self.host);
        Sign::of(&host, guests, move |has_icon| {
            *told.has_icon.lock().unwrap_or_else(PoisonError::into_inner) = Some(has_icon);
        })
    }

    /// Keeps this machine awake while a client is connected, and also while
    /// none is if it `is_to_stay` so, for as long as what is returned lives.
    pub(crate) fn keep_awake(&self, is_to_stay: bool) -> Awake {
        let host: Arc<dyn Attended> = Arc::<Host>::clone(&self.host);
        Awake::of(&host, is_to_stay)
    }

    /// Says that the host listens on `address` from now on.
    pub(crate) fn listens_on(&self, address: std::net::SocketAddr) {
        if let Some(desk) = &self.desk {
            desk.listens_on(address);
        }
    }
}

impl Drop for Reachable {
    fn drop(&mut self) {
        self.over.request();
        if let Some(attending) = self.attending.take()
            && attending.join().is_err()
        {
            tracing::warn!("the thread at the desk ended badly");
        }
    }
}

/// The desk, unless there is none for this host.
fn taken(order: HostOrder) -> Option<Desk> {
    let directory = paths::desk_dir().ok()?;
    match Desk::taken_in(&directory, order) {
        Ok(Some(desk)) => Some(desk),
        Ok(None) => {
            tracing::warn!("another host runs, and it is the one that the interface shows");
            None
        }
        Err(error) => {
            let error = app::chain(&error);
            tracing::warn!(error, "the interface does not see this host");
            None
        }
    }
}

impl Attended for Host {
    fn client(&self) -> Option<(Fingerprint, Rights)> {
        self.place.holder()
    }

    fn going(&self) -> Option<Going> {
        self.place.going()
    }

    fn is_findable(&self) -> Option<bool> {
        self.presence.get().map(Presence::is_connected)
    }

    fn short_name(&self) -> Option<String> {
        let name = self.presence.get()?.name()?;
        Some(name.to_string())
    }

    fn has_icon(&self) -> Option<bool> {
        *self.has_icon.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn allow_control(&self) -> Result<(), Trouble> {
        self.controls.open().map_err(|error| {
            let why = app::chain(error.as_ref());
            tracing::warn!(why, "nobody is let in to control this machine");
            match trouble::of(&error) {
                Trouble::Other => Trouble::NoControl,
                named => named,
            }
        })
    }

    fn stop(&self) {
        tracing::info!("asked to stop by the user of this machine");
        self.stop.request();
    }
}
