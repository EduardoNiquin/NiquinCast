//! What keeps a thread that is put first and never pauses from taking a
//! processor for good.
//!
//! Linux counts how long a real-time thread runs without a pause. At the first
//! of two limits it sends the thread a signal, and at the second it ends the
//! process. The signal is taken here: the thread becomes an ordinary one again,
//! and the stream goes on as it would have without this.

use std::io;
use std::mem;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::process::{Resource, Rlimit, setrlimit};

/// Both limits, in microseconds. The first is six frames at 60 a second. The
/// second has to be at most the 200 ms that the service asks for, and is less:
/// `PipeWire` sets both to those 200 when the host captures a screen, which
/// would end the process without a signal, and cannot raise what is lower.
const LIMITS: Rlimit = Rlimit {
    current: Some(100_000),
    maximum: Some(150_000),
};

static WAS_TAKEN_BACK: AtomicBool = AtomicBool::new(false);

/// Sets the limits of this process, and what happens at the first.
#[allow(unsafe_code, reason = "signals are handled through unsafe calls")]
pub(super) fn guard() -> io::Result<()> {
    let handler: extern "C" fn(libc::c_int) = take_back;
    // SAFETY: all zeroes is an action without flags and with an empty mask.
    let mut action: libc::sigaction = unsafe { mem::zeroed() };
    action.sa_sigaction = handler as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: the action is whole, and its handler does only what a handler of
    // signals may.
    if unsafe { libc::sigaction(libc::SIGXCPU, &raw const action, ptr::null_mut()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(setrlimit(Resource::Rttime, LIMITS)?)
}

/// Whether a thread was taken back since this was last asked.
pub(super) fn was_taken_back() -> bool {
    WAS_TAKEN_BACK.swap(false, Ordering::Relaxed)
}

/// Makes the thread that this is called on an ordinary one. Linux sends the
/// signal to the thread that ran for too long.
#[allow(unsafe_code, reason = "called by the system when a signal comes")]
extern "C" fn take_back(_signal: libc::c_int) {
    // A thread that had this lent may not give up the flag that came with it.
    let ordinary = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
    // SAFETY: all zeroes is what an ordinary thread is given.
    let none: libc::sched_param = unsafe { mem::zeroed() };
    // SAFETY: `errno` is this thread's own. It is put back below, for the call
    // that the signal came in the middle of.
    let errno = unsafe { *libc::__errno_location() };
    // SAFETY: a plain system call about this thread, which reads what outlives
    // it.
    unsafe { libc::sched_setscheduler(0, ordinary, &raw const none) };
    // Linux moved the first limit past the second when it sent the signal: the
    // next thread would get none.
    let _ = setrlimit(Resource::Rttime, LIMITS);
    WAS_TAKEN_BACK.store(true, Ordering::Relaxed);
    // SAFETY: as above.
    unsafe { *libc::__errno_location() = errno };
}

#[cfg(test)]
mod tests {
    use rustix::process::getrlimit;

    use super::*;

    #[test]
    #[allow(unsafe_code, reason = "signals are sent through unsafe calls")]
    fn the_signal_ends_nothing_and_the_limits_are_back_after_it() {
        guard().unwrap();
        assert_eq!(getrlimit(Resource::Rttime), LIMITS);
        // As Linux leaves them when it sends the signal, or as near to it as
        // a process may set them itself.
        let moved = Rlimit {
            current: LIMITS.maximum,
            ..LIMITS
        };
        setrlimit(Resource::Rttime, moved).unwrap();
        assert!(!was_taken_back());

        // SAFETY: the signal goes to this thread, and `guard` handles it.
        assert_eq!(unsafe { libc::raise(libc::SIGXCPU) }, 0);

        assert_eq!(getrlimit(Resource::Rttime), LIMITS);
        assert!(was_taken_back());
        assert!(!was_taken_back());
    }
}
