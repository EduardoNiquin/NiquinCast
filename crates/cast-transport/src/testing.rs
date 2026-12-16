//! Helpers shared by the tests of every backend.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Longer than anything a test waits for: one that waits it out has failed.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

/// Runs `wait` on another thread and returns its result.
///
/// A call that is meant to give up after a time limit is tested through
/// here, so that one which ignores the limit fails its test instead of
/// hanging it.
pub(crate) fn bounded<T: Send + 'static>(wait: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        // Nobody is waiting if the test has already failed.
        let _ = done.send(wait());
    });
    result
        .recv_timeout(PATIENCE)
        .expect("the wait did not end, or it panicked")
}
