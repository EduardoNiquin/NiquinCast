//! This machine kept from going to sleep while a client is connected, and, if
//! its user wants that, for as long as others may come in.

use std::sync::Arc;
use std::thread::{self, JoinHandle};

use cast_awake::backend;
use cast_local::desk::Attended;
use cast_session::StopSignal;
use cast_words::Language;

/// Keeps this machine awake as long as it has to be, until this is dropped.
pub(crate) struct Awake {
    over: StopSignal,
    keeping: Option<JoinHandle<()>>,
}

impl Awake {
    /// Keeps the machine that `host` runs on, also while nobody is connected if
    /// it `is_to_stay` awake.
    pub(crate) fn of(host: &Arc<dyn Attended>, is_to_stay: bool) -> Self {
        let over = StopSignal::new();
        let (host, until) = (Arc::clone(host), over.clone());
        let keeping = thread::Builder::new()
            .name("cast-awake".to_owned())
            .spawn(move || {
                let why = Language::of_the_system().words().host.awake;
                cast_awake::keep(
                    || cast_awake::wanted(host.client().is_some(), is_to_stay),
                    |extent| backend::hold(extent, why),
                    || until.is_requested(),
                );
            })
            .inspect_err(|error| tracing::warn!(%error, "this machine may go to sleep"))
            .ok();
        Self { over, keeping }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.over.request();
        if let Some(keeping) = self.keeping.take()
            && keeping.join().is_err()
        {
            tracing::warn!("the thread that keeps this machine awake ended badly");
        }
    }
}
