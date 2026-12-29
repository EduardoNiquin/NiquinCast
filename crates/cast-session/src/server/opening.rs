//! Opening what a client is streamed, which may take as long as a person
//! takes to answer.

use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;

use cast_identity::{Fingerprint, Rights};

use super::{OpenError, StageFactory};
use crate::{HostStages, StopSignal};

/// Opens the stages of a stream to `client`, which may do what `may` says,
/// or returns `None` when `stop`
/// is requested first.
///
/// They are opened on a thread of their own, because nothing interrupts a
/// desktop that asks its user. After a stop that thread is left behind, and
/// what it opens after all is dropped.
pub(super) fn open(
    factory: &Arc<dyn StageFactory>,
    client: Fingerprint,
    may: Rights,
    stop: &StopSignal,
) -> Option<Result<HostStages, OpenError>> {
    let (opened, stages) = sync_channel(1);
    let opening = thread::Builder::new().name("cast-open".to_owned()).spawn({
        let factory = Arc::clone(factory);
        // Nobody takes them after a stop.
        move || drop(opened.send(factory.open(client, may)))
    });
    let opening = match opening {
        Ok(opening) => opening,
        Err(error) => return Some(Err(error.into())),
    };
    loop {
        match stages.recv_timeout(StopSignal::CHECK_INTERVAL) {
            Ok(outcome) => return Some(outcome),
            Err(RecvTimeoutError::Timeout) if stop.is_requested() => return None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => match opening.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => unreachable!("the thread ends after it has said what it opened"),
            },
        }
    }
}
