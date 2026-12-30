//! How this host is told to stop, from its console and from its desk.

use std::sync::atomic::{AtomicBool, Ordering};

use cast_core::app;
use cast_session::StopSignal;

/// The end of this host, which may come before it lets anybody in.
#[derive(Debug, Default)]
pub(crate) struct Stop {
    signal: StopSignal,
    /// Whether it has got as far as to listen, and looks at the signal.
    listens: AtomicBool,
}

impl Stop {
    /// What is raised once the host is to end in an orderly way.
    pub(crate) const fn signal(&self) -> &StopSignal {
        &self.signal
    }

    /// Says that the host looks at the signal from now on.
    pub(crate) fn listens(&self) {
        self.listens.store(true, Ordering::Release);
    }

    /// Has the host end: in an orderly way if it listens, and at once if not.
    /// It may wait for its user to answer the desktop then, which nothing
    /// interrupts, and has nobody to say goodbye to.
    pub(crate) fn request(&self) {
        if !self.listens.load(Ordering::Acquire) {
            app::stop_at_once();
        }
        self.signal.request();
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use cast_core::undo;

    use super::*;

    /// Set for the process that is to end.
    const ENDS: &str = "CAST_TEST_STOPS_BEFORE_IT_LISTENS";

    #[test]
    fn a_host_that_listens_ends_in_an_orderly_way() {
        let stop = Stop::default();
        stop.listens();
        assert!(!stop.signal().is_requested());

        stop.request();

        assert!(stop.signal().is_requested());
    }

    #[test]
    fn a_host_that_does_not_listen_yet_ends_at_once_and_leaves_nothing_changed() {
        if let Some(file) = std::env::var_os(ENDS) {
            let _changed = undo::at_the_end(move || std::fs::write(file, "put back").unwrap());
            Stop::default().request();
            unreachable!("the process went on");
        }
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("changed");

        let this =
            "stop::tests::a_host_that_does_not_listen_yet_ends_at_once_and_leaves_nothing_changed";
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", this])
            .env(ENDS, &file)
            .output()
            .unwrap();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), "put back");
        assert_eq!(ended.status.code(), Some(130));
    }
}
