//! The side of the host.

use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use cast_core::app;
use cast_core::going::Going;
use cast_core::trouble::Trouble;
use cast_identity::{Fingerprint, Guests, Rights, private};

use crate::HostOrder;

use super::{
    ASK_EXTENSION, Answer, Ask, AskId, DeskError, Invitation, LOCK, STATUS, Served, Status, about,
};

/// How often a host looks whether it is asked for something, and whether
/// what it says of itself is still so. Short enough for a button to feel
/// answered.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a host waits for a desk that somebody else has: one that looks
/// at it has it for a moment, and another host for as long as it runs.
const PATIENCE: Duration = Duration::from_millis(500);

/// How many answers a host remembers besides its last. Whoever asked looks for
/// theirs twice a second, and a user asks for few things in that time.
const ANSWERS_BEFORE: usize = 8;

/// The desk of a host that runs.
#[derive(Debug)]
pub struct Desk {
    directory: PathBuf,
    said: Mutex<Status>,
    /// Locked for as long as this is there.
    pub(super) lock: File,
}

/// What a host does for whoever comes to its desk.
pub trait Attended: Send + Sync {
    /// The client it streams to, and what that one may do.
    fn client(&self) -> Option<(Fingerprint, Rights)>;

    /// How that stream gets to it.
    fn going(&self) -> Option<Going>;

    /// Whether it is connected to the server through which clients are to
    /// find it, if they are.
    fn is_findable(&self) -> Option<bool>;

    /// What a client on another network can ask for it by while it shows a
    /// code, if anything.
    fn short_name(&self) -> Option<String>;

    /// Whether its icon is on the desktop, once that is known.
    fn has_icon(&self) -> Option<bool>;

    /// Makes sure that clients can control this machine, which may take as
    /// long as its user takes to answer the desktop.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when they cannot.
    fn allow_control(&self) -> Result<(), Trouble>;

    /// Has it end.
    fn stop(&self);
}

/// What the desktop says to whether this machine may be controlled.
type Leave = Result<(), Trouble>;

/// Those that wait for the leave to control this machine, which the desktop is
/// asked for once, however many want it.
#[derive(Default)]
struct Waiting {
    /// What the desktop says, once it does, if it was asked.
    leave: Option<Receiver<Leave>>,
    /// Who wants to know, in the order they came.
    who: Vec<(AskId, Purpose)>,
}

/// What the leave to control this machine is asked for.
enum Purpose {
    /// To invite somebody new, who is called so if anything.
    Invitation(Option<String>),
    /// For somebody who is known already.
    Acquaintance,
}

impl Waiting {
    /// Has `id` wait too, and asks the desktop unless that is being done.
    fn add(&mut self, id: AskId, purpose: Purpose, host: &Arc<dyn Attended>) {
        self.who.push((id, purpose));
        self.leave.get_or_insert_with(|| leave_to_control(host));
    }

    /// Has nobody wait for a code any more, as the user of this machine wants
    /// none, or another.
    fn drop_the_invitation(&mut self) {
        self.who
            .retain(|(_, purpose)| matches!(purpose, Purpose::Acquaintance));
    }

    /// What the desktop has said, and who waited for it, once it has.
    fn answered(&mut self) -> Option<(Leave, Vec<(AskId, Purpose)>)> {
        let leave = match self.leave.as_ref()?.try_recv() {
            Ok(leave) => leave,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(Trouble::NoControl),
        };
        self.leave = None;
        Some((leave, std::mem::take(&mut self.who)))
    }
}

impl Desk {
    /// Takes the desk in `directory` for a host that runs by `order`, or
    /// nothing if another host has it. What somebody asked of a host before is
    /// not asked of this one.
    ///
    /// # Errors
    ///
    /// Returns a [`DeskError`] when there can be no desk there.
    pub fn taken_in(directory: &Path, order: HostOrder) -> Result<Option<Self>, DeskError> {
        private::make_dir(directory).map_err(about(directory))?;
        let Some(lock) = lock(&directory.join(LOCK))? else {
            return Ok(None);
        };
        let said = Status {
            order: Some(order),
            ..Status::default()
        };
        let desk = Self {
            directory: directory.to_owned(),
            said: Mutex::new(said.clone()),
            lock,
        };
        for (_, path) in desk.asks()? {
            remove(&path);
        }
        desk.write(&said)?;
        Ok(Some(desk))
    }

    /// Says that the host listens on `address` from now on.
    pub fn listens_on(&self, address: SocketAddr) {
        self.say(|status| status.address = Some(address));
    }

    /// Does for `host` what it is asked for at the desk, and says what it
    /// does and whom its `guests` invite, until `is_over` says so.
    pub fn attend(&self, guests: &Guests, host: &Arc<dyn Attended>, is_over: impl Fn() -> bool) {
        let mut waiting = Waiting::default();
        while !is_over() {
            for (id, ask) in self.asked() {
                match ask {
                    Ask::Stop => host.stop(),
                    Ask::Uninvite => {
                        waiting.drop_the_invitation();
                        guests.uninvite();
                        self.answer(id, Ok(()));
                    }
                    Ask::Invite {
                        may: Rights::Watch,
                        name,
                    } => {
                        waiting.drop_the_invitation();
                        self.answer(id, invite(guests, Rights::Watch, name));
                    }
                    Ask::Invite {
                        may: Rights::Control,
                        name,
                    } => {
                        waiting.drop_the_invitation();
                        waiting.add(id, Purpose::Invitation(name), host);
                    }
                    Ask::AllowControl => {
                        waiting.add(id, Purpose::Acquaintance, host);
                    }
                }
            }
            if let Some((leave, who)) = waiting.answered() {
                for (id, purpose) in who {
                    let outcome = leave.and_then(|()| match purpose {
                        Purpose::Invitation(name) => invite(guests, Rights::Control, name),
                        Purpose::Acquaintance => Ok(()),
                    });
                    self.answer(id, outcome);
                }
            }
            self.show(guests, host.as_ref());
            thread::sleep(LOOK_INTERVAL);
        }
    }

    /// Says who finds the host, whom it streams to and which code it shows.
    fn show(&self, guests: &Guests, host: &dyn Attended) {
        let going = host.going();
        let client = host.client();
        let client = client.map(|(fingerprint, may)| Served { fingerprint, may });
        let (is_findable, has_icon) = (host.is_findable(), host.has_icon());
        let short_name = host.short_name();
        let invited = guests.invited(Instant::now());
        self.say(|status| {
            status.is_findable = is_findable;
            status.has_icon = has_icon;
            status.client = client;
            status.going = steady(status.going, going);
            let shown = status.invitation.take();
            status.invitation = invited.map(|invited| {
                let code = invited.code.to_string();
                // Its time is told once: worked out again it would differ by
                // what the two clocks do.
                let until = shown
                    .filter(|shown| shown.code == code && shown.may == invited.may)
                    .map_or_else(
                        || {
                            SystemTime::now()
                                + invited.until.saturating_duration_since(Instant::now())
                        },
                        |shown| shown.until,
                    );
                Invitation {
                    code,
                    short_name,
                    may: invited.may,
                    until,
                }
            });
        });
    }

    fn answer(&self, to: AskId, outcome: Result<(), Trouble>) {
        let trouble = outcome.err();
        self.say(|status| {
            let before = status.answer.replace(Answer { to, trouble });
            status.answers_before.splice(..0, before);
            status.answers_before.truncate(ANSWERS_BEFORE);
        });
    }

    /// Changes what the host says of itself. Written only if it has changed.
    fn say(&self, change: impl FnOnce(&mut Status)) {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let before = said.clone();
        change(&mut said);
        if *said == before {
            return;
        }
        if let Err(error) = self.write(&said) {
            let error = app::chain(&error);
            tracing::warn!(error, "the interface does not see what this host does");
        }
    }

    fn write(&self, status: &Status) -> Result<(), DeskError> {
        let path = self.directory.join(STATUS);
        let text = serde_json::to_vec(status).map_err(|source| DeskError::NotUnderstood {
            path: path.clone(),
            source,
        })?;
        private::write(&path, &text).map_err(about(path))
    }

    /// What the host was asked for since the last time, in order.
    fn asked(&self) -> Vec<(AskId, Ask)> {
        let asks = self.asks().unwrap_or_else(|error| {
            let error = app::chain(&error);
            tracing::debug!(error, "it is not known what this host is asked for");
            Vec::new()
        });
        asks.into_iter()
            .filter_map(|(id, path)| {
                let text = std::fs::read(&path);
                remove(&path);
                match serde_json::from_slice(&text.ok()?) {
                    Ok(ask) => Some((id, ask)),
                    Err(error) => {
                        tracing::warn!(%error, "this host was asked for something it does not know");
                        self.answer(id, Err(Trouble::Other));
                        None
                    }
                }
            })
            .collect()
    }

    /// The files with what is asked for, the oldest first.
    pub(super) fn asks(&self) -> Result<Vec<(AskId, PathBuf)>, DeskError> {
        let entries = std::fs::read_dir(&self.directory).map_err(about(&self.directory))?;
        let mut asks: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let is_ask = path.extension()? == ASK_EXTENSION;
                let id = AskId(path.file_stem()?.to_str()?.to_owned());
                is_ask.then_some((id, path))
            })
            .collect();
        asks.sort();
        Ok(asks)
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // It may have a code in it.
        remove(&self.directory.join(STATUS));
        // Closing the file is not enough: a program that is being started at
        // this moment has it open too, until it runs.
        if let Err(error) = self.lock.unlock() {
            tracing::warn!(%error, "this host may seem to run for a moment longer");
        }
    }
}

/// What is said of a stream that goes like `now`, where `said` was said last:
/// the same for as long as a person would call it so. What it takes there and
/// back is never twice the same, and each change is written to a file.
fn steady(said: Option<Going>, now: Option<Going>) -> Option<Going> {
    const NOTHING: Duration = Duration::from_millis(3);
    said.filter(|said| {
        now.is_some_and(|now| {
            let is_near = said.round_trip.abs_diff(now.round_trip) <= NOTHING + said.round_trip / 5;
            let but_for_that = Going {
                round_trip: said.round_trip,
                ..now
            };
            is_near && but_for_that == *said
        })
    })
    .or(now)
}

fn invite(guests: &Guests, may: Rights, name: Option<String>) -> Result<(), Trouble> {
    let invited = guests.invite(may, name, Guests::CODE_LIFETIME);
    invited.map(drop).map_err(|error| {
        tracing::error!(%error, "no code could be made up to pair with");
        Trouble::Other
    })
}

/// Asks for the leave to control this machine on a thread of its own, so
/// that the host can be asked to stop meanwhile.
fn leave_to_control(host: &Arc<dyn Attended>) -> Receiver<Leave> {
    let (sender, receiver) = mpsc::channel();
    let host = Arc::clone(host);
    let asking = thread::Builder::new()
        .name("cast-leave".to_owned())
        .spawn(move || {
            // Nobody may wait for it any more.
            let _ = sender.send(host.allow_control());
        });
    if let Err(error) = asking {
        // The sender is gone with it, which says that there is no leave.
        tracing::warn!(%error, "the desktop could not be asked");
    }
    receiver
}

/// Locks the file at `path`, or gives up when somebody else has it for long.
pub(super) fn lock(path: &Path) -> Result<Option<File>, DeskError> {
    let file = private::open_to_lock(path).map_err(about(path))?;
    let deadline = Instant::now() + PATIENCE;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(about(path)(error)),
        }
    }
}

fn remove(path: &Path) {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            tracing::warn!(path = %path.display(), %error, "a file of the desk stays behind");
        }
        _ => {}
    }
}
