//! What two machines have of each other once a host has answered a client.

use crate::Relayed;

/// What a machine that was introduced to another one is given: its end of
/// what the server carries between the two.
///
/// Nobody has proved yet that it is that machine which is at the other end:
/// the server says so.
#[derive(Debug)]
pub enum Met<P> {
    /// A pipe, for few words in some seconds.
    Pipe(P),
    /// A relay, for all there is to say.
    Relay(Relayed),
}
