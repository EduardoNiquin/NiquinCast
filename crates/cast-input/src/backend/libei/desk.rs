//! The connection on which a desktop takes input.
//!
//! The desktop offers a seat, and on it the devices this program asks for:
//! here one pointer that is told where to go. It may take that device back
//! and offer another, as KDE does when its displays change, or accept no
//! input for a while, so somebody has to listen to it all the time.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use reis::PendingRequestResult;
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent, EiEventConverter};
use reis::handshake::EiHandshaker;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::{Errno, retry_on_intr};
use rustix::time::{ClockId, clock_gettime};

use crate::{InputError, Point};

/// What this program calls itself to the desktop.
const NAME: &str = "NiquinCast";

/// How long a desktop that agreed gets to offer a pointer. It has nobody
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
    /// has offered a pointer.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Backend`] when it offers none.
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
        // Made before it is known whether there is a pointer: if there is
        // none, dropping it ends the thread.
        let desk = Self {
            offered,
            socket,
            listening: Some(listening),
        };
        desk.offered.wait_for_a_pointer(PATIENCE)?;
        Ok(desk)
    }

    /// Moves the pointer to `place`, if the desktop offers one now.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Ended`] once the connection is over.
    pub(super) fn move_pointer(&self, place: Point) -> Result<(), InputError> {
        match &*self.offered.now() {
            Offer::Nothing => Ok(()),
            Offer::Pointer(pointer) => pointer.go_to(place).map_err(|_| InputError::Ended),
            Offer::Over(_) => Err(InputError::Ended),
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
#[derive(Debug, Default)]
enum Offer {
    /// No pointer: not yet, or not for now.
    #[default]
    Nothing,
    Pointer(Pointer),
    /// The connection is over, for this reason until somebody took it.
    Over(Option<DeskError>),
}

/// What the desktop offers, as the thread that listens to it keeps it.
#[derive(Debug, Default)]
struct Offered {
    offer: Mutex<Offer>,
    changed: Condvar,
}

impl Offered {
    fn now(&self) -> MutexGuard<'_, Offer> {
        // An offer is replaced in one go: a panic leaves none by halves.
        self.offer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, pointer: Pointer) {
        *self.now() = Offer::Pointer(pointer);
        self.changed.notify_all();
    }

    /// Takes back the pointer that `device` is, if it is the one offered.
    fn take_back(&self, device: &Device) {
        let mut offer = self.now();
        if matches!(&*offer, Offer::Pointer(pointer) if pointer.device == *device) {
            *offer = Offer::Nothing;
        }
    }

    fn end(&self, error: DeskError) {
        *self.now() = Offer::Over(Some(error));
        self.changed.notify_all();
    }

    /// # Errors
    ///
    /// Returns [`InputError::Backend`] when the connection ends first, or
    /// `patience` does.
    fn wait_for_a_pointer(&self, patience: Duration) -> Result<(), InputError> {
        let (mut offer, _) = self
            .changed
            .wait_timeout_while(self.now(), patience, |offer| {
                matches!(offer, Offer::Nothing)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let error = match &mut *offer {
            Offer::Pointer(_) => return Ok(()),
            Offer::Over(error) => error.take(),
            Offer::Nothing => None,
        };
        let error = error.unwrap_or(DeskError::NoPointer);
        Err(InputError::Backend(Box::new(error)))
    }
}

/// A pointer the desktop lets this program move.
#[derive(Debug)]
struct Pointer {
    connection: Connection,
    device: Device,
    absolute: ei::PointerAbsolute,
}

impl Pointer {
    /// # Errors
    ///
    /// Fails when the connection is over.
    fn go_to(&self, place: Point) -> Result<(), DeskError> {
        // A desktop that does not read is told no more until it does: it
        // would find the pointer's whole way there, to be gone through.
        if !sent(&self.connection)? {
            return Ok(());
        }
        self.absolute.motion_absolute(place.x, place.y);
        self.device
            .device()
            .frame(self.connection.serial(), microseconds_now());
        sent(&self.connection)?;
        Ok(())
    }
}

/// Why a desktop takes no more input.
#[derive(Debug, thiserror::Error)]
enum DeskError {
    /// It agreed to be controlled and offers nothing to do it with.
    #[error("the desktop offered no pointer")]
    NoPointer,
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

/// Greets the desktop, asks it for a pointer, and keeps in `offered` what
/// it offers, until the connection is over.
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
                    added
                        .seat
                        .bind_capabilities(DeviceCapability::PointerAbsolute.into());
                }
                EiEvent::DeviceAdded(added) => {
                    let device = added.device.device();
                    if device.version() >= WAITS_TO_BE_READY {
                        device.ready();
                    }
                }
                EiEvent::DeviceResumed(resumed) => {
                    let device = resumed.device;
                    if let Some(absolute) = device.interface::<ei::PointerAbsolute>() {
                        uses += 1;
                        device.device().start_emulating(connection.serial(), uses);
                        offered.put(Pointer {
                            connection: connection.clone(),
                            device,
                            absolute,
                        });
                    }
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

/// Sends what waits to be sent. Returns whether all of it went: a desktop
/// that does not read leaves no room for more.
fn sent(connection: &Connection) -> Result<bool, DeskError> {
    match connection.flush() {
        Ok(()) => Ok(true),
        Err(Errno::AGAIN) => Ok(false),
        Err(error) => Err(DeskError::Lost(error.into())),
    }
}

fn broken(error: impl std::fmt::Display) -> DeskError {
    DeskError::Protocol(error.to_string())
}

/// The time by the clock the protocol counts in.
fn microseconds_now() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    let seconds = u64::try_from(now.tv_sec).unwrap_or_default();
    let microseconds = u64::try_from(now.tv_nsec / 1_000).unwrap_or_default();
    seconds * 1_000_000 + microseconds
}

#[cfg(test)]
mod tests;
