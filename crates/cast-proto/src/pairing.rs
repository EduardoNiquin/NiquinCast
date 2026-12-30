//! What two machines say to pair with each other.

use cast_identity::{Proof, Share};

/// One step of the exchange by which a client and a host find out that they
/// were given the same code.
///
/// The client sends its share, the host its own, the client its proof, and
/// the host, if that is right, its own. What the two are made of is for
/// `cast-identity` to say. The host then has one more thing to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// The share of the sender, which says nothing of the code.
    Share(Share),
    /// The proof of the sender that it has the code.
    Proof(Proof),
    /// The server through which the host is found from other networks, as that
    /// prints itself, if there is one.
    FoundThrough(Option<String>),
}
