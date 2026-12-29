//! What clients control this machine through, and when its user is asked for
//! it.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use cast_core::{app, paths};
use cast_identity::{Guests, Rights, StoreError};
use cast_input::{Gamepads, Injector};

use crate::Source;
use crate::guests::GuestOptions;

/// File, inside the application's data directory, in which it is remembered
/// that the user of this machine lets its pointer and keyboard be used. The
/// name is from when it was the pointer alone; an answer from then is not
/// taken for one about both.
const MEMORY: &str = "shared-pointer";

/// How much a host needs that clients can control this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// No client will.
    None,
    /// A client that is known may, if it comes.
    Known,
    /// The user has just asked for it.
    Asked,
}

impl Need {
    /// That of a host with these `guests`, started with `options`, that
    /// streams `source`. Nobody is asked for anything yet.
    pub(crate) fn of(
        options: &GuestOptions,
        guests: &Guests,
        source: &Source,
    ) -> Result<Self, StoreError> {
        // Read also when it does not matter: a host that does not know its
        // guests must say so when it starts.
        let is_known = guests.may_be_controlled()?;
        let is_asked = options.pair == Some(Rights::Control) || !options.allow_control.is_empty();
        Ok(match source {
            Source::Screen(_) if is_asked => Self::Asked,
            Source::Screen(_) if is_known => Self::Known,
            // There is nothing in a test pattern to control.
            Source::Screen(_) | Source::TestPattern(_) => Self::None,
        })
    }
}

/// What clients control this machine through.
#[derive(Debug)]
pub(crate) struct Controls {
    /// Whether there is anything to control in what is streamed.
    is_of_use: bool,
    /// Where it is remembered that the user of this machine agreed to it, or
    /// nothing for as long as it is not to be controlled.
    memory: Mutex<Option<PathBuf>>,
}

impl Controls {
    /// Those of a host that streams `source`. No client controls this
    /// machine, whatever it may do, until they are opened.
    pub(crate) fn of(source: &Source) -> Self {
        Self {
            is_of_use: matches!(source, Source::Screen(_)),
            memory: Mutex::default(),
        }
    }

    /// Asks the user of this machine for its pointer and keyboard, if they
    /// have not been asked yet: now, while they are there to answer. Says so
    /// if there are no gamepads to go with them.
    pub(crate) fn open(&self) -> anyhow::Result<()> {
        if self.memory().is_some() {
            return Ok(());
        }
        anyhow::ensure!(
            self.is_of_use,
            "there is nothing to control in a test pattern"
        );
        let memory = paths::data_dir()?.join(MEMORY);
        cast_input::backend::injector(&memory).map(drop)?;
        // Said now, and not to every client that comes.
        if let Err(error) = cast_input::backend::gamepads() {
            let error = app::chain(&error);
            tracing::warn!(error, "clients control this machine without gamepads");
        }
        *self.memory() = Some(memory);
        Ok(())
    }

    /// Opens them for a host that needs them as `need` says.
    pub(crate) fn open_for(&self, need: Need) -> anyhow::Result<()> {
        match need {
            Need::None => Ok(()),
            Need::Asked => self.open().context(
                "this machine cannot be controlled; without `--allow-control`, and with `--pair` \
                 alone, clients only watch",
            ),
            // Wanted some other day: no reason not to stream today.
            Need::Known => {
                if let Err(error) = self.open() {
                    let error = app::chain(error.as_ref());
                    tracing::warn!(
                        error,
                        "clients only watch: this machine cannot be controlled"
                    );
                }
                Ok(())
            }
        }
    }

    /// What a client that controls this machine plugs its gamepads into, if
    /// this machine takes any.
    pub(crate) fn gamepads() -> Option<Box<dyn Gamepads>> {
        cast_input::backend::gamepads().ok()
    }

    /// Where the leave is remembered that a client goes by which may do what
    /// `may` says, if it controls this machine.
    fn leave_for(&self, may: Rights) -> Option<PathBuf> {
        self.memory().clone().filter(|_| may == Rights::Control)
    }

    /// What a client that may do what `may` says controls this machine
    /// through, if it may. A desktop that no longer agrees leaves it to
    /// watch.
    pub(crate) fn injector_for(&self, may: Rights) -> Option<Box<dyn Injector>> {
        match cast_input::backend::injector(&self.leave_for(may)?) {
            Ok(injector) => {
                tracing::info!("the client controls this machine");
                Some(injector)
            }
            Err(error) => {
                let error = app::chain(&error);
                tracing::warn!(
                    error,
                    "the client only watches: this machine cannot be controlled"
                );
                None
            }
        }
    }

    fn memory(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use cast_identity::{Fingerprint, KnownClients};
    use clap::Parser;

    use super::*;
    use crate::Cli;

    /// A directory for the list of the clients that a host knows.
    fn home() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn source(arguments: &[&str]) -> Source {
        Source::chosen_by(&parsed(arguments)).unwrap()
    }

    fn parsed(arguments: &[&str]) -> Cli {
        Cli::try_parse_from([&["cast-host"], arguments].concat()).unwrap()
    }

    /// How much a host needs to be controlled that is started with
    /// `arguments` and has its list in `home`.
    fn need_of(arguments: &[&str], home: &tempfile::TempDir) -> Result<Need, StoreError> {
        let cli = parsed(arguments);
        let known = KnownClients::in_directory(home.path());
        let named = cli.guests.allow_control.clone();
        let guests = Guests::new(Fingerprint::from([1; 32]), known, named);
        Need::of(&cli.guests, &guests, &source(arguments))
    }

    #[test]
    fn the_desktop_is_asked_for_control_only_if_a_client_may_have_it() {
        let nobody = home();
        let named = "ab".repeat(32);
        for (arguments, need) in [
            (&[][..], Need::None),
            (&["--pair"], Need::None),
            (&["--pair", "control"], Need::Asked),
            (&["--allow-control", &named], Need::Asked),
            (&["--test-pattern", "--pair", "control"], Need::None),
        ] {
            assert_eq!(need_of(arguments, &nobody).unwrap(), need, "{arguments:?}");
        }

        let list = |may: &str| {
            format!(
                r#"{{"form":1,"known":[{{"fingerprint":"{named}","may":"{may}","name":null}}]}}"#
            )
        };
        for (may, need) in [("watch", Need::None), ("control", Need::Known)] {
            let home = home();
            std::fs::write(home.path().join("clients.json"), list(may)).unwrap();
            assert_eq!(need_of(&[], &home).unwrap(), need, "{may}");
            assert_eq!(need_of(&["--test-pattern"], &home).unwrap(), Need::None);
        }
    }

    #[test]
    fn a_host_that_cannot_read_whom_it_knows_does_not_start() {
        let home = home();
        std::fs::write(home.path().join("clients.json"), "{").unwrap();

        for arguments in [&[][..], &["--test-pattern"]] {
            assert!(need_of(arguments, &home).is_err());
        }
    }

    #[test]
    fn only_a_client_that_may_control_this_machine_gets_what_that_takes() {
        // Not opened here: that would ask the desktop.
        let agreed = PathBuf::from("agreed");
        let controls = Controls::of(&source(&[]));
        assert_eq!(controls.leave_for(Rights::Control), None);

        *controls.memory() = Some(agreed.clone());

        assert_eq!(controls.leave_for(Rights::Control), Some(agreed));
        assert_eq!(controls.leave_for(Rights::Watch), None);
    }

    #[test]
    fn nobody_is_asked_for_the_pointer_of_a_test_pattern() {
        let controls = Controls::of(&source(&["--test-pattern"]));

        assert!(controls.open().is_err());
        assert_eq!(controls.leave_for(Rights::Control), None);
    }
}
