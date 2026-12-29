//! The reliable messages that the peer has yet to say it took.
//!
//! What QUIC acknowledges is gone with its connection, and nobody can ask
//! for how much of it that was. So each message has a number, the same by
//! whichever way it goes, and is kept until the peer says that it took it: by
//! another way it then goes again, and the peer leaves out what it has.

use std::collections::VecDeque;

use bytes::Bytes;

use super::super::line::Violation;

const NEVER_SENT: Violation = "the peer took a message never sent";

/// The most messages kept: what a user does within a second.
const MOST_MESSAGES: usize = 1_024;

/// The most bytes kept, unless one message alone is larger. A message that
/// finds no room waits for it.
const MOST_BYTES: usize = 256 * 1024;

/// The messages sent and not confirmed, in order.
#[derive(Debug, Default)]
pub(super) struct Unconfirmed {
    messages: VecDeque<Bytes>,
    /// The number of the first of them.
    first: u64,
    bytes: usize,
}

impl Unconfirmed {
    /// Whether a message of `len` bytes may be added.
    pub(super) fn has_room_for(&self, len: usize) -> bool {
        self.messages.is_empty()
            || (self.messages.len() < MOST_MESSAGES && self.bytes.saturating_add(len) <= MOST_BYTES)
    }

    /// Adds `message`, which has the next number.
    pub(super) fn add(&mut self, message: Bytes) {
        self.bytes += message.len();
        self.messages.push_back(message);
    }

    /// The number of the oldest message not confirmed, or of the next one.
    pub(super) fn first(&self) -> u64 {
        self.first
    }

    /// The message numbered `number`, or the oldest if that one is confirmed
    /// already, with its number. None if it has yet to be added.
    pub(super) fn at(&self, number: u64) -> Option<(u64, Bytes)> {
        let number = number.max(self.first);
        let place = usize::try_from(number - self.first).ok()?;
        let message = self.messages.get(place)?;
        Some((number, message.clone()))
    }

    /// Forgets the messages numbered below `taken`, which the peer has.
    /// Returns whether there were any.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that took what was never sent.
    pub(super) fn confirm(&mut self, taken: u64) -> Result<bool, Violation> {
        // A beat may come after one that was sent later.
        let count = usize::try_from(taken.saturating_sub(self.first)).unwrap_or(usize::MAX);
        if count > self.messages.len() {
            return Err(NEVER_SENT);
        }
        for message in self.messages.drain(..count) {
            self.bytes -= message.len();
            self.first += 1;
        }
        Ok(count > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(byte: u8) -> Bytes {
        Bytes::from(vec![byte; 10])
    }

    fn three_messages() -> Unconfirmed {
        let mut unconfirmed = Unconfirmed::default();
        for byte in 0..3 {
            unconfirmed.add(message(byte));
        }
        unconfirmed
    }

    #[test]
    fn a_message_is_kept_by_its_number_until_the_peer_has_it() {
        let mut unconfirmed = three_messages();
        assert_eq!(unconfirmed.at(1), Some((1, message(1))));

        assert_eq!(unconfirmed.confirm(2), Ok(true));

        assert_eq!(unconfirmed.first(), 2);
        // Whoever was at one that is confirmed goes on with the oldest.
        assert_eq!(unconfirmed.at(0), Some((2, message(2))));
        assert_eq!(unconfirmed.at(3), None);
        unconfirmed.add(message(3));
        assert_eq!(unconfirmed.at(3), Some((3, message(3))));
    }

    #[test]
    fn an_older_word_of_the_peer_changes_nothing() {
        let mut unconfirmed = three_messages();
        unconfirmed.confirm(2).unwrap();

        assert_eq!(unconfirmed.confirm(1), Ok(false));
        assert_eq!(unconfirmed.confirm(2), Ok(false));

        assert_eq!(unconfirmed.first(), 2);
    }

    #[test]
    fn a_peer_that_took_what_was_never_sent_broke_the_rules() {
        let mut unconfirmed = three_messages();

        assert_eq!(unconfirmed.confirm(4), Err(NEVER_SENT));
        assert_eq!(unconfirmed.confirm(u64::MAX), Err(NEVER_SENT));
        assert_eq!(unconfirmed.confirm(3), Ok(true));
    }

    #[test]
    fn what_is_kept_is_bounded_in_messages_and_bytes() {
        let mut many = Unconfirmed::default();
        for _ in 0..MOST_MESSAGES {
            assert!(many.has_room_for(1));
            many.add(Bytes::from_static(&[0]));
        }
        assert!(!many.has_room_for(1));
        many.confirm(1).unwrap();
        assert!(many.has_room_for(1));

        // One that is too large goes alone, or it would never go.
        let mut large = Unconfirmed::default();
        assert!(large.has_room_for(MOST_BYTES + 1));
        large.add(Bytes::from(vec![0; MOST_BYTES]));
        assert!(!large.has_room_for(1));
        large.confirm(1).unwrap();
        assert!(large.has_room_for(MOST_BYTES));
    }
}
