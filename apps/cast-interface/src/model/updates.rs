//! Whether there is a newer version, for a user who wants to hear of it.

use std::sync::mpsc::{Receiver, TryRecvError};

use cast_updates::{Known, Version};

use crate::machine::{Machine, Newest};

/// Looks for a newer version, once a day at the most.
pub(crate) struct Updates {
    /// What is known by now, from this start of the program or an earlier one.
    known: Known,
    asking: Option<Receiver<Newest>>,
}

impl Updates {
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        let now = machine.now();
        let known = machine.known_versions().unwrap_or_else(|| {
            // On a first start nobody is asked: the user has a day to say that
            // they do not want it.
            let known = Known::nothing(now);
            let _ = machine.keep_known_versions(&known);
            known
        });
        Self {
            known,
            asking: None,
        }
    }

    /// The version that is newer than the one that runs, if one is known and
    /// the user `wants` to hear of it.
    pub(crate) fn newer(&self, wants: bool) -> Option<Version> {
        let newer = self.known.newer_than(Version::that_runs());
        newer.filter(|_| wants)
    }

    /// Asks if it is time to and the user `wants` that, and takes in what is
    /// answered.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine, wants: bool) {
        if !wants {
            self.asking = None;
            return;
        }
        if let Some(asking) = &self.asking {
            match asking.try_recv() {
                Ok(Ok(newest)) => {
                    self.known.learn(newest);
                    let _ = machine.keep_known_versions(&self.known);
                }
                Err(TryRecvError::Empty) => return,
                // It is asked again tomorrow, which is soon enough.
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {}
            }
            self.asking = None;
        }
        let now = machine.now();
        if self.known.is_old(now) {
            self.known.ask(now);
            // Kept before anybody is asked. If it cannot be, each start of the
            // program would ask again, so then nobody is.
            if machine.keep_known_versions(&self.known).is_ok() {
                self.asking = Some(machine.newest_version());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_core::trouble::Trouble;

    use super::*;
    use crate::testing::{Pretended, a_newer_version};

    const DAY: Duration = Duration::from_hours(24);

    /// A machine on which the program was started first a day ago.
    fn a_day_later() -> (Pretended, Updates) {
        let machine = Pretended::default();
        let updates = Updates::of(&machine);
        machine.passes(DAY);
        (machine, updates)
    }

    #[test]
    fn a_newer_version_is_known_once_somebody_was_asked_and_after_the_next_start() {
        let (machine, mut updates) = a_day_later();
        let newer = a_newer_version();

        updates.refresh(&machine, true);
        assert_eq!(updates.newer(true), None);
        machine.is_told_of_versions(Ok(Some(newer)));
        updates.refresh(&machine, true);

        assert_eq!(updates.newer(true), Some(newer));
        assert_eq!(Updates::of(&machine).newer(true), Some(newer));
    }

    #[test]
    fn nobody_is_asked_on_a_first_start_nor_twice_in_a_day_however_often_it_starts() {
        let machine = Pretended::default();
        Updates::of(&machine).refresh(&machine, true);
        assert_eq!(machine.times_asked_for_versions(), 0);

        machine.passes(DAY);
        for failure in [true, false] {
            let mut updates = Updates::of(&machine);
            updates.refresh(&machine, true);
            if failure {
                machine.is_told_of_versions(Err(Trouble::Other));
            }
            updates.refresh(&machine, true);
            updates.refresh(&machine, true);
            assert_eq!(machine.times_asked_for_versions(), 1);
        }

        machine.passes(DAY);
        Updates::of(&machine).refresh(&machine, true);
        assert_eq!(machine.times_asked_for_versions(), 2);
    }

    #[test]
    fn a_user_who_does_not_want_it_is_told_nothing_and_nobody_is_asked() {
        let (machine, mut updates) = a_day_later();

        updates.refresh(&machine, false);
        assert_eq!(machine.times_asked_for_versions(), 0);

        updates.refresh(&machine, true);
        machine.is_told_of_versions(Ok(Some(a_newer_version())));
        updates.refresh(&machine, true);
        assert_eq!(updates.newer(false), None);
    }

    #[test]
    fn who_cannot_remember_having_asked_does_not_ask() {
        let (machine, mut updates) = a_day_later();
        machine.breaks_its_files();

        updates.refresh(&machine, true);

        assert_eq!(machine.times_asked_for_versions(), 0);
    }

    #[test]
    fn a_release_that_was_taken_back_is_spoken_of_no_more() {
        let (machine, mut updates) = a_day_later();
        for (told, newer) in [
            (Some(a_newer_version()), Some(a_newer_version())),
            (None, None),
        ] {
            updates.refresh(&machine, true);
            machine.is_told_of_versions(Ok(told));
            updates.refresh(&machine, true);
            assert_eq!(updates.newer(true), newer);
            machine.passes(DAY);
        }
    }
}
