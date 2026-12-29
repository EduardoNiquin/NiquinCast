//! The thread that listens, and what it needs of Windows.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::core::w;

use super::failed::{CallFailed, failed};
use super::follow::Listener;
use super::output::DefaultOutput;
use crate::AudioError;
use crate::backend::capture::Queue;

/// A thread that listens. Dropping it ends the thread.
#[derive(Debug)]
pub(super) struct Listening {
    /// Gone once nobody wants to listen any more.
    wanted: Option<Sender<Infallible>>,
    thread: Option<JoinHandle<()>>,
}

impl Listening {
    /// Starts to listen to the default output, leaving what it plays in
    /// `queue`, stamped with the time from `epoch` to its capture. What goes
    /// wrong is reported through `queue`.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when there is no thread to be had.
    pub(super) fn start(queue: Arc<Queue>, epoch: Instant) -> Result<Self, AudioError> {
        let (wanted, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("cast-audio".to_owned())
            .spawn(move || {
                // Also when this thread panics: whoever waits must hear of it.
                let _ended = EndOnDrop(&queue);
                if let Err(failure) = listen(&queue, epoch, &stopped) {
                    queue.fail(failure);
                }
            })
            .map_err(|error| AudioError::Backend(Box::new(error)))?;
        Ok(Self {
            wanted: Some(wanted),
            thread: Some(thread),
        })
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.wanted = None;
        if let Some(thread) = self.thread.take() {
            // A panic of that thread has been logged; there is nothing to
            // add to it here.
            let _ = thread.join();
        }
    }
}

/// Listens until the other end of `stopped` is gone, on the thread that
/// calls it.
fn listen(queue: &Queue, epoch: Instant, stopped: &Receiver<Infallible>) -> Result<(), CallFailed> {
    // Dropped last: everything of COM has to go before it.
    let _com = Com::enter()?;
    let _priority = Priority::of_sound();
    Listener::new(DefaultOutput::new()?, || epoch.elapsed()).listen(queue, stopped);
    Ok(())
}

/// Says that there will be no more sound once it is dropped.
struct EndOnDrop<'a>(&'a Queue);

impl Drop for EndOnDrop<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The use of COM by this thread.
struct Com;

impl Com {
    #[allow(unsafe_code, reason = "COM is entered through an unsafe call")]
    fn enter() -> Result<Self, CallFailed> {
        // SAFETY: this thread is new and has not entered COM in another
        // way. `Com` leaves it on the same thread, which it never moves
        // from.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(failed("CoInitializeEx"))?;
        Ok(Self)
    }
}

impl Drop for Com {
    #[allow(unsafe_code, reason = "COM is left through an unsafe call")]
    fn drop(&mut self) {
        // SAFETY: the counterpart of the call in `enter`, which succeeded.
        // What was made with COM is gone by then.
        unsafe { CoUninitialize() };
    }
}

/// The priority that Windows gives to threads that handle sound, so that a
/// game that keeps every processor busy does not hold this one up.
struct Priority(HANDLE);

impl Priority {
    /// Takes it for this thread. None where Windows does not give it, which
    /// makes gaps likelier and nothing worse.
    #[allow(unsafe_code, reason = "priorities are asked for through unsafe calls")]
    fn of_sound() -> Option<Self> {
        let mut task = 0;
        // SAFETY: the name is a constant that ends in a zero, and the task
        // outlives the call.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &raw mut task) } {
            Ok(handle) => Some(Self(handle)),
            Err(error) => {
                tracing::debug!(%error, "the thread that listens has no priority");
                None
            }
        }
    }
}

impl Drop for Priority {
    #[allow(unsafe_code, reason = "priorities are given back through unsafe calls")]
    fn drop(&mut self) {
        // SAFETY: the handle came from the call in `of_sound`, on the same
        // thread, and is given back once. The thread ends if this fails.
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}
