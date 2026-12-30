//! What the interface asks of a host or a client that it starts, as their
//! command lines say it.
//!
//! The tests of the two programs read these, so that neither side changes
//! alone.

use std::net::SocketAddr;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

/// The UDP port a host listens on unless it is told otherwise.
pub const PORT: u16 = 47800;

/// How a host is to run, or runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOrder {
    /// Where it listens.
    pub listen: SocketAddr,
    /// Whether it helps clients to a shorter way.
    pub direct: bool,
    /// The server through which its clients find it, if any, as that prints
    /// it.
    pub server: Option<String>,
    /// Whether what this machine plays goes with the picture.
    pub sound: bool,
    /// The most megabits per second a stream may take.
    pub megabits: NonZeroU32,
    /// Whether this machine is kept from going to sleep also while nobody is
    /// connected. A host of an earlier version does not say.
    #[serde(default)]
    pub keep_awake: bool,
    /// The display it shows, by its id, where a program chooses that; the main
    /// one without. A host of an earlier version does not say.
    #[serde(default)]
    pub display: Option<String>,
}

impl HostOrder {
    /// What follows the name of the program.
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec![
            format!("--listen={}", self.listen),
            format!("--bitrate={}", self.megabits),
        ];
        arguments.extend((!self.direct).then(|| "--no-direct".to_owned()));
        arguments.extend(self.server.as_deref().map(found_through));
        arguments.extend((!self.sound).then(|| "--no-sound".to_owned()));
        arguments.extend(self.keep_awake.then(|| "--keep-awake".to_owned()));
        let display = self.display.as_ref();
        arguments.extend(display.map(|display| format!("--display={display}")));
        arguments
    }
}

/// What a client is to show, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is an option of its own of the client"
)]
pub struct ClientOrder {
    /// The host, as it was paired.
    pub address: String,
    /// Whether to look for a shorter way to it.
    pub direct: bool,
    /// The server that finds it where it does not answer at its address, if
    /// any, as that prints it.
    pub server: Option<String>,
    /// Whether to play its sound.
    pub sound: bool,
    /// Whether each frame waits for the display.
    pub vsync: bool,
    /// Whether the window begins over the whole display.
    pub full_screen: bool,
}

impl ClientOrder {
    /// What follows the name of the program.
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        // Whoever gives the order tells the user why there is no stream, and
        // how it goes.
        let mut arguments = ["--no-explaining", "--tell"].map(str::to_owned).to_vec();
        arguments.extend((!self.direct).then(|| "--no-direct".to_owned()));
        arguments.extend(self.server.as_deref().map(found_through));
        arguments.extend((!self.sound).then(|| "--no-sound".to_owned()));
        arguments.extend((!self.vsync).then(|| "--no-vsync".to_owned()));
        arguments.extend(self.full_screen.then(|| "--full-screen".to_owned()));
        // Whatever the user typed there, it is an address and no option.
        arguments.extend(["--".to_owned(), self.address.clone()]);
        arguments
    }
}

/// The option that names `server` to either program.
fn found_through(server: &str) -> String {
    format!("--signal={server}")
}
