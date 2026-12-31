//! `RealtimeKit`, the service that lends real-time scheduling to the programs
//! of whoever sits at a Linux machine. Sound servers and desktops use it. It
//! asks its user nothing.
//!
//! A lower nice value would be lent too, but counts only among the threads of
//! one control group, and a desktop gives each program a group of its own.

mod runaway;
#[cfg(test)]
mod tests;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use tokio::runtime::Runtime;
use zbus::{Proxy, connection};

use crate::PriorityError;

const SERVICE: &str = "org.freedesktop.RealtimeKit1";
const SERVICE_PATH: &str = "/org/freedesktop/RealtimeKit1";

/// The least of the real-time priorities: before every ordinary thread, beside
/// a desktop that puts its pictures together, and behind sound.
const PRIORITY: u32 = 1;

/// How long the service may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// How often to look whether a thread had to be taken back.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// Asks the service for one thread after another, on a thread of its own, so
/// that nobody waits for the answer.
pub(super) struct Asking {
    /// The threads to ask for, as the kernel numbers them.
    threads: Sender<u64>,
}

impl Asking {
    pub(super) fn begin() -> Result<Self, PriorityError> {
        runaway::guard().map_err(|error| PriorityError::Backend(error.into()))?;
        Self::over(connection::Builder::system)
    }

    /// Asks over the connections that `service` makes, one for each question:
    /// there are a few in a stream.
    fn over(
        service: impl Fn() -> connection::Builder<'static> + Send + 'static,
    ) -> Result<Self, PriorityError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| PriorityError::Backend(error.into()))?;
        let (threads, asked) = mpsc::channel();
        thread::Builder::new()
            .name("cast-priority".to_owned())
            .spawn(move || ask_for_each(&asked, &runtime, service))
            .map_err(|error| PriorityError::Backend(error.into()))?;
        Ok(Self { threads })
    }

    /// Has the thread that calls this put first, a moment later.
    pub(super) fn for_this_thread(&self) {
        let thread = rustix::thread::gettid().as_raw_nonzero().get();
        // Nobody takes it if the thread that asks is gone, and then nothing
        // is lost but this.
        let _ = self.threads.send(u64::from(thread.unsigned_abs()));
    }
}

/// Asks for each thread in `asked` until nobody adds any. That the service
/// refuses is said once.
fn ask_for_each(
    asked: &Receiver<u64>,
    runtime: &Runtime,
    service: impl Fn() -> connection::Builder<'static>,
) {
    let mut is_refused = false;
    loop {
        match asked.recv_timeout(LOOK_INTERVAL) {
            Ok(thread) => match runtime.block_on(ask(service(), thread)) {
                Ok(()) => tracing::debug!(thread, "a thread is put first"),
                Err(error) if !is_refused => {
                    is_refused = true;
                    tracing::warn!(
                        %error,
                        "a busy machine may hold the stream up: no thread is put first"
                    );
                }
                Err(error) => tracing::debug!(%error, thread, "a thread is not put first"),
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if runaway::was_taken_back() {
            tracing::warn!("a thread that ran for too long without a pause is put first no more");
        }
    }
}

/// Asks the service to put `thread` of this process first.
async fn ask(service: connection::Builder<'_>, thread: u64) -> zbus::Result<()> {
    let connection = service.method_timeout(PATIENCE).build().await?;
    let service = Proxy::new(&connection, SERVICE, SERVICE_PATH, SERVICE).await?;
    service
        .call("MakeThreadRealtime", &(thread, PRIORITY))
        .await
}
