//! How the programs of one machine start and speak to each other.
//!
//! The interface starts a host and clients as programs of their own
//! ([`Program`]), and says on their command lines what its user wants
//! ([`HostOrder`], [`ClientOrder`]). A client ends when its stream does, and
//! its exit code says why. A host outlives the interface that started it, so
//! the two speak through the [desk]: files that only the user of
//! this machine can read. See ADR 0069.
//!
//! A host can also be started when its user [logs in](login), without anybody
//! at the machine. See ADR 0075.

pub mod asked;
mod backend;
mod console;
pub mod desk;
pub mod firewall;
pub mod login;
mod order;
mod program;
mod watched;

pub use self::console::ClicksIgnored;
pub use self::order::{ClientOrder, HostOrder, PORT};
pub use self::program::{Program, answer_of};
pub use self::watched::{Teller, Watched};
