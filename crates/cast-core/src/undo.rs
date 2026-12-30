//! What a program changed outside of itself and has to put back.
//!
//! What a value puts back when it is dropped stays changed if the process
//! exits without dropping it, as one does that is told to stop at once. What is
//! undone here is undone in either case.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Those that are not undone yet, the oldest first.
static TO_UNDO: Mutex<Vec<Arc<Change>>> = Mutex::new(Vec::new());

/// Something that was changed, with what puts it back until that has run.
struct Change(Mutex<Option<Box<dyn FnOnce() + Send>>>);

impl Change {
    /// Puts it back, or waits for whoever is about it.
    fn undo(&self) {
        let mut undo = locked(&self.0);
        if let Some(undo) = undo.take() {
            undo();
        }
    }
}

/// Something that is put back once this is dropped, or sooner if the process
/// [stops at once](crate::app::stop_at_once).
#[must_use = "it is put back once this is dropped"]
pub struct Changed(Arc<Change>);

impl fmt::Debug for Changed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Changed").finish_non_exhaustive()
    }
}

impl Drop for Changed {
    fn drop(&mut self) {
        self.0.undo();
        locked(&TO_UNDO).retain(|change| !Arc::ptr_eq(change, &self.0));
    }
}

/// Has `undo` put back what this program has just changed, once and by the end
/// of the process at the latest.
///
/// A process that crashes or that the system ends puts nothing back.
pub fn at_the_end(undo: impl FnOnce() + Send + 'static) -> Changed {
    let change = Arc::new(Change(Mutex::new(Some(Box::new(undo)))));
    locked(&TO_UNDO).push(Arc::clone(&change));
    Changed(change)
}

/// Puts all of it back, the newest first, for a process that is about to exit.
pub(crate) fn all() {
    // Copied, so that nobody waits for the list while something is undone.
    let changes = locked(&TO_UNDO).clone();
    for change in changes.iter().rev() {
        change.undo();
    }
}

/// What `mutex` holds, also if a thread panicked with it: a step that was taken
/// out is gone, and the others are as they were.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn a_change_is_undone_once_whoever_comes_to_it() {
        let undone = Arc::new(AtomicUsize::new(0));
        let changed = at_the_end({
            let undone = Arc::clone(&undone);
            move || {
                undone.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_eq!(undone.load(Ordering::Relaxed), 0);

        changed.0.undo();
        drop(changed);

        assert_eq!(undone.load(Ordering::Relaxed), 1);
    }
}
