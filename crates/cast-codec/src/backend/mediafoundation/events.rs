//! What an encoder that works on its own says: a thread that waits for it
//! and passes it on. The encoder says it to whoever asks, and a call that
//! asks waits, so nobody who has a limit to their patience can ask it
//! themselves.

#![allow(
    unsafe_code,
    reason = "every function in this module calls into Media Foundation"
)]

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use cast_core::urgent;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaEvent, IMFMediaEventGenerator, IMFTransform, MEError, METransformHaveOutput,
    METransformNeedInput, MF_E_SHUTDOWN, MF_EVENT_FLAG_NONE,
};
use windows::core::Interface;

use super::call::{CallError, called};
use super::transform::MftError;
use super::turns::Event;

/// What `encoder` says from now on, until it is shut down.
pub(super) fn of(encoder: &IMFTransform) -> Result<Receiver<Event>, MftError> {
    let generator = called("QueryInterface(IMFMediaEventGenerator)", encoder.cast())?;
    let generator = Shared(generator);
    let (says, events) = mpsc::channel();
    thread::Builder::new()
        .name("encoder-events".to_owned())
        .spawn(move || listen(&generator, &says))
        .map_err(MftError::Thread)?;
    Ok(events)
}

/// What an encoder speaks through, on another thread than it was made on.
struct Shared(IMFMediaEventGenerator);

// SAFETY: as for `Mft`; events are waited for on one thread while the
// encoder works on others, which is what they are there for.
unsafe impl Send for Shared {}

/// Passes on what the encoder of `generator` says, until it is shut down
/// or nobody listens.
fn listen(generator: &Shared, says: &Sender<Event>) {
    urgent::this_thread_is();
    loop {
        // SAFETY: a call on an object that is alive. It waits until there
        // is an event, or the encoder is shut down.
        let heard = called("IMFMediaEventGenerator::GetEvent", unsafe {
            generator.0.GetEvent(MF_EVENT_FLAG_NONE)
        });
        let event = match heard.and_then(|event| event_of(&event)) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(failure) if failure.code == MF_E_SHUTDOWN => return,
            Err(failure) => Event::Failed(failure.to_string()),
        };
        let is_last = matches!(event, Event::Failed(_));
        if says.send(event).is_err() || is_last {
            return;
        }
    }
}

/// What `event` says, if it is something that matters here.
fn event_of(event: &IMFMediaEvent) -> Result<Option<Event>, CallError> {
    // SAFETY: calls on an object that is alive.
    let (kind, status) = unsafe {
        (
            called("IMFMediaEvent::GetType", event.GetType())?,
            called("IMFMediaEvent::GetStatus", event.GetStatus())?,
        )
    };
    called("the encoder, by an event,", status.ok())?;
    let is = |known: i32| i32::try_from(kind) == Ok(known);
    Ok(if is(METransformNeedInput.0) {
        Some(Event::WantsPicture)
    } else if is(METransformHaveOutput.0) {
        Some(Event::HasFrame)
    } else if is(MEError.0) {
        Some(Event::Failed("it did not say why".to_owned()))
    } else {
        None
    })
}
