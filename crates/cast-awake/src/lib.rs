//! Keeps a machine from going to sleep by itself while others need it.
//!
//! What is kept, and when, is the same on every system ([`wanted`],
//! [`keep`]); how a system is told is for the [`backend`]. Whoever sits at the
//! machine can send it to sleep as ever, and so can its lid. See ADR 0075.

pub mod backend;

use std::thread;
use std::time::Duration;

/// How often to look whether something else is to be kept.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// What is kept from going to sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// The machine. Its screen may turn off and be locked.
    Machine,
    /// The screen too: of one that is off there is no picture.
    WithItsScreen,
}

/// Keeps what it was made for until it is dropped.
pub trait Hold: Send {}

/// Reasons why a machine cannot be kept awake.
#[derive(Debug, thiserror::Error)]
pub enum AwakeError {
    /// This build has no way of saying so to this system.
    #[error("this build cannot keep this system awake")]
    Unavailable,
    /// The system cannot be told, or refuses.
    #[error("the system may go to sleep")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// What has to be kept of a machine that somebody watches, or that others may
/// come in to at any time if it `is_to_stay`.
#[must_use]
pub const fn wanted(is_watched: bool, is_to_stay: bool) -> Option<Extent> {
    match (is_watched, is_to_stay) {
        (true, _) => Some(Extent::WithItsScreen),
        (false, true) => Some(Extent::Machine),
        (false, false) => None,
    }
}

/// Keeps what `wanted` says at each moment, by what `hold` takes for it, until
/// `is_over`. What cannot be kept is tried again once something else is wanted.
pub fn keep(
    wanted: impl Fn() -> Option<Extent>,
    mut hold: impl FnMut(Extent) -> Result<Box<dyn Hold>, AwakeError>,
    is_over: impl Fn() -> bool,
) {
    let mut kept = None;
    // There until the next one is, so that the machine is never let go of
    // between two.
    let mut _held = None;
    while !is_over() {
        let now = wanted();
        if now != kept {
            _held = now.and_then(|extent| {
                hold(extent)
                    .inspect(|_| tracing::debug!(?extent, "kept from going to sleep"))
                    .inspect_err(|error| {
                        let cause = std::error::Error::source(error);
                        let cause = cause.map(ToString::to_string);
                        tracing::warn!(%error, cause, "this machine is not kept awake");
                    })
                    .ok()
            });
            kept = now;
        }
        thread::sleep(LOOK_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What was taken and let go of, in order.
    type Told = Arc<Mutex<Vec<(&'static str, Extent)>>>;

    struct Taken(Extent, Told);

    impl Hold for Taken {}

    impl Drop for Taken {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(("let go", self.0));
        }
    }

    /// Goes through what is `wanted`, one after the other, with a system that
    /// refuses the first `refusals` times.
    fn told_of(wanted: &[Option<Extent>], refusals: usize) -> Vec<(&'static str, Extent)> {
        let told = Told::default();
        let left = RefCell::new(wanted.iter());
        let is_over = Cell::new(false);
        let mut refusals = refusals;
        keep(
            || {
                let mut left = left.borrow_mut();
                let next = left.next().copied().flatten();
                is_over.set(left.len() == 0);
                next
            },
            |extent| {
                if refusals > 0 {
                    refusals -= 1;
                    return Err(AwakeError::Unavailable);
                }
                told.lock().unwrap().push(("take", extent));
                Ok(Box::new(Taken(extent, Arc::clone(&told))))
            },
            || is_over.get(),
        );
        let told = told.lock().unwrap();
        told.clone()
    }

    #[test]
    fn a_screen_that_is_watched_stays_on_and_a_machine_that_is_to_be_reached_awake() {
        assert_eq!(wanted(false, false), None);
        assert_eq!(wanted(false, true), Some(Extent::Machine));
        assert_eq!(wanted(true, false), Some(Extent::WithItsScreen));
        assert_eq!(wanted(true, true), Some(Extent::WithItsScreen));
    }

    #[test]
    fn what_is_kept_is_let_go_of_when_it_is_wanted_no_more_and_at_the_end() {
        let [machine, all] = [Extent::Machine, Extent::WithItsScreen];

        let told = told_of(&[None, Some(all), Some(all), None, Some(machine)], 0);

        let expected = [
            ("take", all),
            ("let go", all),
            ("take", machine),
            ("let go", machine),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn a_machine_is_never_let_go_of_between_two() {
        let [machine, all] = [Extent::Machine, Extent::WithItsScreen];

        let told = told_of(&[Some(machine), Some(all)], 0);

        assert_eq!(
            told[..3],
            [("take", machine), ("take", all), ("let go", machine)]
        );
    }

    #[test]
    fn a_system_that_refuses_is_asked_again_when_something_else_is_wanted() {
        let [machine, all] = [Extent::Machine, Extent::WithItsScreen];

        let told = told_of(&[Some(machine), Some(machine), Some(all)], 1);

        assert_eq!(told, [("take", all), ("let go", all)]);
    }
}
