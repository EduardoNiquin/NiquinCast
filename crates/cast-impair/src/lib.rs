//! A link between a client and its host, made worse on purpose.
//!
//! A [`Relay`] stands between the two: a client sends to the relay instead
//! of to its host, and the relay carries datagrams each way as a link in
//! the chosen [`Conditions`] would, at a limited rate behind a queue of
//! limited size, with a delay, losing some of what the host sends. A
//! [`Link`] also loses some of what the client sends, and varies the
//! delay. The relay sees nothing of what the datagrams hold, so an
//! encrypted connection and the host's proof of its identity cross it
//! unchanged.
//!
//! The tests of the transport put a relay in front of their hosts, and the
//! `cast-link` program puts one between a client and a host on a real
//! network.

mod conditions;
mod lane;
mod port;
mod relay;
mod report;

pub use conditions::{Conditions, Jitter, Link, Loss};
pub use port::port_of_its_own;
pub use relay::{Dial, Relay, RelayError, Way};
pub use report::{Counts, Totals};
