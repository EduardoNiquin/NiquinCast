//! The connection on which a desktop takes input.
//!
//! The desktop offers a seat, and on it the devices this program asks for:
//! a pointer that is told where to go, with its buttons and its wheel, one
//! that is told how far, and a keyboard. It may take a device back and offer another, as KDE does
//! when its displays change, or accept no input from it for a while, so
//! somebody has to listen to it all the time.

use std::collections::BTreeSet;
use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cast_frame::Switch;
use reis::PendingRequestResult;
use reis::ei;
use reis::event::{Device, DeviceCapability, EiEvent, EiEventConverter};
use reis::handshake::EiHandshaker;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::retry_on_intr;

use super::device::{InUse, sent};
use crate::{Action, InputError};

/// What this program calls itself to the desktop.
const NAME: &str = "NiquinCast";

/// What this program needs of the devices of a desktop, on one or on
/// several of them.
const WANTED: [DeviceCapability; 5] = [
    DeviceCapability::Pointer,
    DeviceCapability::PointerAbsolute,
    DeviceCapability::Button,
    DeviceCapability::Scroll,
    DeviceCapability::Keyboard,
];

/// How long a desktop that agreed gets to offer its devices. It has nobody
/// left to ask, and KDE takes less than a millisecond.
const PATIENCE: Duration = Duration::from_secs(5);

/// The version of a device from which on it waits to be told that this
/// side has understood what it is.
const WAITS_TO_BE_READY: u32 = 3;

/// A desktop that takes input from this program.
#[derive(Debug)]
pub(super) struct Desk {
    offered: Arc<Offered>,
    /// The socket of the connection, to end it by.
    socket: UnixStream,
    listening: Option<JoinHandle<()>>,
}

impl Desk {
    /// Greets the desktop at the other end of `socket`, and returns once it
    /// has offered a pointer and a keyboard.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Backend`] when it does not offer both.
    pub(super) fn reached_through(socket: UnixStream) -> Result<Self, InputError> {
        let context = socket.try_clone().and_then(ei::Context::new);
        let context = context.map_err(|error| InputError::Backend(Box::new(error)))?;
        let offered = Arc::new(Offered::default());
        let listening = thread::Builder::new()
            .name("cast-input".to_owned())
            .spawn({
                let offered = Arc::clone(&offered);
                move || {
                    let error = match listen(&context, &offered) {
                        Ok(never) => match never {},
                        Err(error) => error,
                    };
                    tracing::debug!(%error, "the desktop takes no more input");
                    offered.end(error);
                }
            })
            .map_err(|error| InputError::Backend(Box::new(error)))?;
        // Made before it is known what is offered: if that is not enough,
        // dropping it ends the thread.
        let desk = Self {
            offered,
            socket,
            listening: Some(listening),
        };
        desk.offered.wait_for_all(PATIENCE)?;
        Ok(desk)
    }

    /// Does `action`, if the desktop offers a device for it now, and says
    /// whether it was done. The release of what was pressed is owed to the
    /// desktop until there is a device for it again.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Ended`] once the connection is over.
    pub(super) fn inject(&self, action: Action) -> Result<bool, InputError> {
        match &mut *self.offered.now() {
            Offer::Over(_) => Err(InputError::Ended),
            Offer::Devices(devices) => devices.inject(action).map_err(|_| InputError::Ended),
        }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // What the other thread waits for. It fails if the desktop has
        // ended the connection, and then that thread is not waiting.
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(listening) = self.listening.take() {
            // A panic there has been logged, and leaves nothing to undo.
            let _ = listening.join();
        }
    }
}

/// What the desktop offers at the moment.
#[derive(Debug)]
enum Offer {
    /// The devices it accepts input from.
    Devices(Devices),
    /// The connection is over, for this reason until somebody took it.
    Over(Option<DeskError>),
}

impl Default for Offer {
    fn default() -> Self {
        Self::Devices(Devices::default())
    }
}

/// The devices from which a desktop accepts input: none for a while, or
/// some of those that are needed.
#[derive(Debug, Default)]
struct Devices {
    in_use: Vec<InUse>,
    /// What was to be let go of while there was no device for it. KDE goes
    /// on holding it when it puts one device in the place of another. No
    /// more than the buttons and keys there are.
    owed: BTreeSet<Switch>,
}

impl Devices {
    fn inject(&mut self, action: Action) -> io::Result<bool> {
        // A desktop that does not read is told nothing new until it does:
        // it would find all of it there, to be gone through. What was
        // pressed is let go of all the same, which adds no more than was
        // pressed before.
        let adds = !matches!(action, Action::Release(_));
        if adds && !self.all_sent()? {
            return Ok(false);
        }
        let done = self.in_use.iter().any(|device| device.does(action));
        match action {
            Action::Release(switch) if !done => {
                self.owed.insert(switch);
            }
            _ => {
                self.all_sent()?;
            }
        }
        Ok(done)
    }

    /// Adds `device`, and lets go through it of what is owed.
    fn put(&mut self, device: InUse) {
        self.owed
            .retain(|&switch| !device.does(Action::Release(switch)));
        self.in_use.push(device);
    }

    fn take_back(&mut self, device: &Device) {
        self.in_use.retain(|in_use| !in_use.is(device));
    }

    /// Whether they do all that is wanted.
    fn are_all(&self) -> bool {
        WANTED
            .iter()
            .all(|&wanted| self.in_use.iter().any(|device| device.can(wanted)))
    }

    /// Sends what waits to be sent, and says whether all of it went. They
    /// share a connection, so one of them speaks for all.
    fn all_sent(&self) -> io::Result<bool> {
        self.in_use.first().map_or(Ok(true), InUse::sent)
    }
}

/// What the desktop offers, as the thread that listens to it keeps it.
#[derive(Debug, Default)]
struct Offered {
    offer: Mutex<Offer>,
    changed: Condvar,
}

impl Offered {
    fn now(&self) -> MutexGuard<'_, Offer> {
        // Every change leaves an offer that can be used, so a panic
        // leaves none by halves.
        self.offer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, device: InUse) {
        if let Offer::Devices(devices) = &mut *self.now() {
            devices.put(device);
        }
        self.changed.notify_all();
    }

    fn take_back(&self, device: &Device) {
        if let Offer::Devices(devices) = &mut *self.now() {
            devices.take_back(device);
        }
    }

    fn end(&self, error: DeskError) {
        *self.now() = Offer::Over(Some(error));
        self.changed.notify_all();
    }

    /// Waits until the desktop offers all that is wanted.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Backend`] when the connection ends first, or
    /// `patience` does.
    fn wait_for_all(&self, patience: Duration) -> Result<(), InputError> {
        let (mut offer, _) = self
            .changed
            .wait_timeout_while(
                self.now(),
                patience,
                |offer| matches!(offer, Offer::Devices(devices) if !devices.are_all()),
            )
            .unwrap_or_else(PoisonError::into_inner);
        let error = match &mut *offer {
            Offer::Devices(devices) if devices.are_all() => return Ok(()),
            Offer::Devices(_) => None,
            Offer::Over(error) => error.take(),
        };
        let error = error.unwrap_or(DeskError::NotAll);
        Err(InputError::Backend(Box::new(error)))
    }
}

/// Why a desktop takes no more input.
#[derive(Debug, thiserror::Error)]
enum DeskError {
    /// It agreed to be controlled and does not offer all it takes.
    #[error("the desktop did not offer both a pointer and a keyboard")]
    NotAll,
    /// The connection failed, or was closed without a word.
    #[error("the connection to the desktop is over")]
    Lost(#[from] io::Error),
    /// The desktop said that it ends the connection.
    #[error("the desktop ended the connection: {0}")]
    Ended(String),
    /// The desktop did not follow the protocol.
    #[error("the desktop did not follow the protocol of libei: {0}")]
    Protocol(String),
}

/// Never made: [`listen`] ends with an error only.
enum Never {}

/// Greets the desktop, asks it for the devices that are wanted, and keeps
/// in `offered` what it offers, until the connection is over.
fn listen(desktop: &ei::Context, offered: &Offered) -> Result<Never, DeskError> {
    let mut greeting = EiHandshaker::new(NAME, ei::handshake::ContextType::Sender);
    let greeted = loop {
        let answered = greeting.handle_event(next_message(desktop)?);
        if let Some(greeted) = answered.map_err(broken)? {
            break greeted;
        }
    };

    let mut events = EiEventConverter::new(desktop, greeted);
    let connection = events.connection().clone();
    // Each time a device is used anew is told apart from the others.
    let mut uses = 0;
    loop {
        events
            .handle_event(next_message(desktop)?)
            .map_err(broken)?;
        while let Some(event) = events.next_event() {
            match event {
                EiEvent::SeatAdded(added) => {
                    added.seat.bind_capabilities(WANTED.into_iter().collect());
                }
                EiEvent::DeviceAdded(added) => {
                    let device = added.device.device();
                    if device.version() >= WAITS_TO_BE_READY {
                        device.ready();
                    }
                }
                EiEvent::DeviceResumed(resumed) => {
                    uses += 1;
                    offered.put(InUse::begun(&connection, resumed.device, uses));
                }
                EiEvent::DevicePaused(paused) => offered.take_back(&paused.device),
                EiEvent::DeviceRemoved(removed) => offered.take_back(&removed.device),
                EiEvent::Disconnected(said) => {
                    let why = said.explanation.unwrap_or_default();
                    return Err(DeskError::Ended(format!("{:?} {why}", said.reason)));
                }
                _ => {}
            }
        }
        // What does not go now goes with what is sent next.
        sent(&connection)?;
    }
}

/// The next message of `desktop`, however long it takes.
///
/// The streams `reis` 0.7 has for this are not used: they stop listening
/// for good after a wake-up that brought no whole message (ADR 0046).
fn next_message(desktop: &ei::Context) -> Result<ei::Event, DeskError> {
    loop {
        match desktop.pending_event() {
            Some(PendingRequestResult::Request(message)) => return Ok(message),
            Some(PendingRequestResult::ParseError(error)) => return Err(broken(error)),
            // About something that has just gone.
            Some(PendingRequestResult::InvalidObject(_)) => {}
            None => {
                let mut readable = [PollFd::new(desktop, PollFlags::IN)];
                retry_on_intr(|| poll(&mut readable, None)).map_err(io::Error::from)?;
                desktop.read()?;
            }
        }
    }
}

fn broken(error: impl std::fmt::Display) -> DeskError {
    DeskError::Protocol(error.to_string())
}

#[cfg(test)]
mod tests;
