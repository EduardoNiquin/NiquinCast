//! Where a host that runs and the interface meet.
//!
//! A host keeps its desk for as long as it runs: it writes there what a user
//! wants to see of it, and does what is asked of it there. The interface can
//! come and go meanwhile. The desk is a directory that only the user of this
//! machine can look into, so whoever can read a code there or ask the host
//! to stop could read the private key of the machine too.
//!
//! - `host.lock` is locked by the host that has the desk. The system lets go
//!   of it when the host ends, however it does, so a host that crashed is
//!   never taken for one that runs.
//! - `host.json` is what it says of itself.
//! - Each file `*.ask` is one thing asked of it. It takes them away.
//!
//! `window.lock` and `window.call` are between two windows of the interface.

mod host;
mod only_window;
mod visitor;

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::SystemTime;

use cast_core::going::Going;
use cast_core::trouble::Trouble;
use cast_identity::{Fingerprint, Rights};
use serde::{Deserialize, Serialize};

use crate::HostOrder;

pub use self::host::{Attended, Desk};
pub use self::only_window::OnlyWindow;
pub use self::visitor::Visitor;

/// Name of the file that the host has locked.
const LOCK: &str = "host.lock";
/// Name of the file with what the host says.
const STATUS: &str = "host.json";
/// Extension of a file with something asked.
const ASK_EXTENSION: &str = "ask";

/// What a host says of itself. What it does not say, as one of an earlier
/// version, is as in a host that has yet to begin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// How it was told to run.
    pub order: Option<HostOrder>,
    /// Where it listens, once it does. Until then it is starting, and may
    /// wait for its user to answer the desktop.
    pub address: Option<SocketAddr>,
    /// Whether it is connected to the server through which its clients are to
    /// find it, if they are.
    pub is_findable: Option<bool>,
    /// Whether its icon is on the desktop, once that is known.
    pub has_icon: Option<bool>,
    /// The client it streams to.
    pub client: Option<Served>,
    /// How that stream gets to it. What it takes there and back is about
    /// that much: it is said anew when it has changed for somebody who reads
    /// it.
    pub going: Option<Going>,
    /// The code it shows.
    pub invitation: Option<Invitation>,
    /// What came of the last thing it was asked for.
    pub answer: Option<Answer>,
    /// The answers before that one, for whoever has not looked since. It
    /// remembers a few.
    pub answers_before: Vec<Answer>,
}

impl Status {
    /// What came of `ask`, once the host has answered it.
    #[must_use]
    pub fn answer_to(&self, ask: &AskId) -> Option<&Answer> {
        let answers = self.answer.iter().chain(&self.answers_before);
        answers.into_iter().find(|answer| answer.to == *ask)
    }
}

/// A client that a host streams to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Served {
    /// Which it is.
    pub fingerprint: Fingerprint,
    /// What it may do.
    pub may: Rights,
}

/// A code that a host shows.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    /// The code, as it is written.
    pub code: String,
    /// What a client on another network types in the place of an address, once
    /// the server of the host has given it that. A host of an earlier version
    /// does not say.
    #[serde(default)]
    pub short_name: Option<String>,
    /// What the client that has it may do from then on.
    pub may: Rights,
    /// When its time runs out.
    pub until: SystemTime,
}

impl std::fmt::Debug for Invitation {
    /// Says nothing of the code: it must never reach a log by accident.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invitation")
            .field("may", &self.may)
            .field("until", &self.until)
            .finish_non_exhaustive()
    }
}

/// What came of something that a host was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// What it answers.
    pub to: AskId,
    /// Why it could not be done, if it could not.
    pub trouble: Option<Trouble>,
}

/// Something that a host is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ask {
    /// To show a code that lets one more client in.
    Invite {
        /// What the client may do from then on.
        may: Rights,
        /// What to call it, if anything.
        name: Option<String>,
    },
    /// To ask its user for the leave that a client goes by which was let in to
    /// control this machine without a code.
    AllowControl,
    /// To take the code back.
    Uninvite,
    /// To end.
    Stop,
}

/// By which the answer to something asked is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AskId(String);

/// Reasons why a desk cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum DeskError {
    /// A file of it could not be read or written.
    #[error("could not use `{}`", path.display())]
    Io {
        /// The file, or the directory.
        path: PathBuf,
        /// Underlying failure.
        #[source]
        source: io::Error,
    },
    /// What a file says is not understood, as when the two programs are of
    /// different versions.
    #[error("`{}` is not understood", path.display())]
    NotUnderstood {
        /// The file.
        path: PathBuf,
        /// Underlying failure.
        #[source]
        source: serde_json::Error,
    },
}

/// Turns a failure of the system about `path` into an error.
fn about(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> DeskError {
    let path = path.into();
    |source| DeskError::Io { path, source }
}

#[cfg(test)]
mod tests;
