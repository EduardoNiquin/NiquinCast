//! The priorities of Windows, which every program may give its own threads.

use std::sync::Once;

use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

/// Has this thread run before those of any ordinary program. Windows still
/// gives a moment to a thread that has waited for seconds, so that nothing
/// stands still for good.
#[allow(unsafe_code, reason = "priorities are set through unsafe calls")]
pub(super) fn put_first() {
    static REFUSED: Once = Once::new();
    // SAFETY: a call about this thread alone, by the handle that always means
    // it.
    let set = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    if let Err(error) = set {
        REFUSED.call_once(|| {
            tracing::warn!(%error, "a busy machine may hold the stream up: no thread is put first");
        });
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Threading::GetThreadPriority;

    use super::*;

    #[test]
    #[allow(unsafe_code, reason = "priorities are read through unsafe calls")]
    fn windows_puts_the_thread_that_asks_first_and_no_other() {
        // SAFETY: as in `put_first`.
        let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let before = priority();

        let first = std::thread::spawn(move || {
            put_first();
            priority()
        });

        assert_eq!(first.join().unwrap(), THREAD_PRIORITY_TIME_CRITICAL.0);
        assert_eq!(priority(), before);
    }
}
