//! The icon that shows the user of this machine that others may come in, and
//! who has.
//!
//! It is this program's and not the interface's: it is there for as long as
//! anybody can come in, whoever started the host and whichever window is
//! closed. See ADR 0073.

use std::cell::RefCell;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_core::app;
use cast_identity::{Fingerprint, Guests, Rights};
use cast_local::Program;
use cast_local::desk::Attended;
use cast_session::StopSignal;
use cast_tray::{Labels, Seen, Signed, Wish};
use cast_words::{Host, Language};

/// The program whose window the icon opens.
const INTERFACE: &str = "niquincast";

/// How long a desktop may take to show the icon before it is said that it has
/// no place for it.
const SETTLING: Duration = Duration::from_secs(5);

/// The icon of this host, there until this is dropped.
pub(crate) struct Sign {
    over: StopSignal,
    keeping: Option<JoinHandle<()>>,
}

impl Sign {
    /// Shows an icon for `host`, which lets its `guests` in. `tell` hears
    /// whether it can be seen, once that is known.
    pub(crate) fn of(
        host: &Arc<dyn Attended>,
        guests: &Arc<Guests>,
        tell: impl Fn(bool) + Send + 'static,
    ) -> Self {
        let over = StopSignal::new();
        let (host, guests, until) = (Arc::clone(host), Arc::clone(guests), over.clone());
        let keeping = thread::Builder::new()
            .name("cast-sign".to_owned())
            .spawn(move || {
                let program = Served {
                    words: Language::of_the_system().words().host,
                    host,
                    guests,
                    tell,
                    since: Instant::now(),
                    called: RefCell::default(),
                    windows: RefCell::default(),
                };
                keep(&program, || until.is_requested());
            })
            .inspect_err(|error| tracing::warn!(%error, "there is no icon"))
            .ok();
        Self { over, keeping }
    }
}

impl Drop for Sign {
    fn drop(&mut self) {
        self.over.request();
        if let Some(keeping) = self.keeping.take()
            && keeping.join().is_err()
        {
            tracing::warn!("the thread of the icon ended badly");
        }
    }
}

fn keep<T: Fn(bool)>(program: &Served<T>, is_over: impl Fn() -> bool) {
    let labels = Labels {
        open: program.words.open.to_owned(),
        stop: program.words.stop.to_owned(),
    };
    let (wish, wishes) = mpsc::channel();
    match cast_tray::backend::icon(&program.seen(), labels, wish) {
        Ok(mut icon) => cast_tray::keep(icon.as_mut(), &wishes, program, is_over),
        Err(error) => {
            // As on a machine that nobody sits at.
            tracing::warn!(error = app::chain(&error), "there is no icon");
            (program.tell)(false);
        }
    }
}

/// This host, as its icon knows it.
struct Served<T> {
    words: Host,
    host: Arc<dyn Attended>,
    guests: Arc<Guests>,
    tell: T,
    since: Instant,
    /// What the client is called that was seen last. A look at each turn
    /// would read a file ten times a second.
    called: RefCell<Option<(Fingerprint, String)>>,
    /// The windows that were opened, until it is known that they are closed.
    windows: RefCell<Vec<Program>>,
}

impl<T> Served<T> {
    fn name_of(&self, client: Fingerprint) -> String {
        let mut called = self.called.borrow_mut();
        match called.as_ref() {
            Some((known, name)) if *known == client => name.clone(),
            _ => {
                let name = self.guests.name_of(client);
                *called = Some((client, name.clone()));
                name
            }
        }
    }
}

impl<T: Fn(bool)> Signed for Served<T> {
    fn seen(&self) -> Seen {
        // A program that has ended is there until somebody asks how.
        self.windows
            .borrow_mut()
            .retain_mut(|window| window.ended().is_none());
        let client = self.host.client();
        let client = client.map(|(client, may)| (self.name_of(client), may));
        seen(&self.words, client.as_ref())
    }

    fn is_shown(&self, is_shown: bool) {
        if is_shown || self.since.elapsed() >= SETTLING {
            (self.tell)(is_shown);
        }
    }

    fn wish(&self, wish: Wish) {
        match wish {
            Wish::Stop => self.host.stop(),
            // One that is open already comes to the front, and this one ends.
            Wish::Open(token) => match Program::start_in_front(INTERFACE, token) {
                Ok(window) => self.windows.borrow_mut().push(window),
                Err(error) => tracing::warn!(%error, "the window could not be opened"),
            },
        }
    }
}

/// What is to be seen of a host that streams to `client`, if it does.
fn seen(words: &Host, client: Option<&(String, Rights)>) -> Seen {
    Seen {
        text: client.map_or_else(
            || words.nobody.to_owned(),
            |(name, may)| (words.connected)(name, *may),
        ),
        is_watched: client.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use cast_core::going::Going;
    use cast_core::trouble::Trouble;
    use cast_identity::KnownClients;

    use super::*;

    /// A host that streams to whom a test says.
    #[derive(Default)]
    struct Played {
        client: Mutex<Option<(Fingerprint, Rights)>>,
        is_stopped: AtomicBool,
    }

    impl Attended for Played {
        fn client(&self) -> Option<(Fingerprint, Rights)> {
            *self.client.lock().unwrap()
        }

        fn going(&self) -> Option<Going> {
            None
        }

        fn short_name(&self) -> Option<String> {
            None
        }

        fn is_findable(&self) -> Option<bool> {
            None
        }

        fn has_icon(&self) -> Option<bool> {
            None
        }

        fn allow_control(&self) -> Result<(), Trouble> {
            Ok(())
        }

        fn stop(&self) {
            self.is_stopped.store(true, Ordering::Relaxed);
        }
    }

    fn served<T: Fn(bool)>(
        host: &Arc<Played>,
        directory: &std::path::Path,
        since: Instant,
        tell: T,
    ) -> Served<T> {
        let known = KnownClients::in_directory(directory);
        Served {
            words: Language::English.words().host,
            host: Arc::<Played>::clone(host),
            guests: Arc::new(Guests::new(Fingerprint::from([1; 32]), known, Vec::new())),
            tell,
            since,
            called: RefCell::default(),
            windows: RefCell::default(),
        }
    }

    #[test]
    fn it_says_who_is_there_and_what_they_do() {
        let (host, directory) = (Arc::default(), tempfile::tempdir().unwrap());
        let program = served(&host, directory.path(), Instant::now(), |_| {});

        let alone = program.seen();
        *host.client.lock().unwrap() = Some((Fingerprint::from([0xAB; 32]), Rights::Control));
        let watched = program.seen();
        *host.client.lock().unwrap() = Some((Fingerprint::from([0xCD; 32]), Rights::Watch));
        let by_another = program.seen();

        assert!(!alone.is_watched && watched.is_watched);
        assert_eq!(alone.text, program.words.nobody);
        let named = (program.words.connected)("abababab", Rights::Control);
        assert_eq!(watched.text, named);
        let named = (program.words.connected)("cdcdcdcd", Rights::Watch);
        assert_eq!(by_another.text, named);
    }

    #[test]
    fn to_stop_at_the_icon_stops_the_host() {
        let (host, directory) = (Arc::default(), tempfile::tempdir().unwrap());
        let program = served(&host, directory.path(), Instant::now(), |_| {});

        program.wish(Wish::Stop);

        assert!(host.is_stopped.load(Ordering::Relaxed));
    }

    #[test]
    fn that_there_is_no_icon_is_told_once_the_desktop_had_time() {
        let (host, directory) = (Arc::default(), tempfile::tempdir().unwrap());
        let told = Cell::new(None);
        let tell = |is_shown| told.set(Some(is_shown));

        let new = served(&host, directory.path(), Instant::now(), tell);
        new.is_shown(false);
        assert_eq!(told.get(), None);
        new.is_shown(true);
        assert_eq!(told.get(), Some(true));

        let Some(long_ago) = Instant::now().checked_sub(SETTLING) else {
            return;
        };
        served(&host, directory.path(), long_ago, tell).is_shown(false);
        assert_eq!(told.get(), Some(false));
    }
}
