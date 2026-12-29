//! Whether there is a newer version of the program than the one that runs.
//!
//! GitHub is asked which release is the latest ([`newest()`]), at most once a
//! day ([`Known`]). Nothing of the answer is used but a version, which has to
//! have the form of one ([`Version`]); where it is described is worked out
//! here. Nothing is downloaded and nothing installed. See ADR 0074.

mod known;
mod newest;
mod version;

pub use self::known::Known;
pub use self::newest::{UpdateError, newest};
pub use self::version::Version;
