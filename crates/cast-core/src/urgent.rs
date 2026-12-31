//! Threads that a stream waits for.
//!
//! A thread says of itself that it is urgent, wherever it belongs, and the
//! program decides what comes of it: how a system puts a thread before others
//! is no business of the layers. Where a program decided nothing, nothing does.
//! See ADR 0089.

use std::sync::OnceLock;

/// Puts the thread that calls it before others.
type PutFirst = Box<dyn Fn() + Send + Sync>;

static PUT_FIRST: OnceLock<PutFirst> = OnceLock::new();

/// Has `how` called on each thread that says from now on that it is urgent. It
/// must neither fail nor take long. A program decides this once: what it says
/// later is not heeded.
pub fn put_first_by(how: impl Fn() + Send + Sync + 'static) {
    if PUT_FIRST.set(Box::new(how)).is_err() {
        tracing::debug!("it is decided already how urgent threads are put first");
    }
}

/// Says that a stream is held up whenever this thread is. For threads that wait
/// most of the time and have little to do when they are woken.
pub fn this_thread_is() {
    if let Some(put_first) = PUT_FIRST.get() {
        put_first();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn a_thread_that_is_urgent_is_put_first_as_the_program_decided_at_first() {
        // Nobody has decided anything yet.
        this_thread_is();
        let (put, first) = mpsc::channel();
        put_first_by(move || put.send(thread::current().id()).unwrap());
        put_first_by(|| panic!("this came too late"));

        let urgent = thread::spawn(|| {
            this_thread_is();
            thread::current().id()
        });

        let urgent = urgent.join().unwrap();
        // What puts threads first is kept for good, so nobody hangs up.
        assert_eq!(first.try_recv(), Ok(urgent));
        assert!(first.try_recv().is_err());
    }
}
