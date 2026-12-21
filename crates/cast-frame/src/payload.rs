//! Bytes that are handed on with the memory they arrived in.

use std::fmt;
use std::ops::Deref;

/// The bytes at the end of a buffer, after a header that was read off it.
///
/// A frame arrives inside a message, and a picture inside a frame, each
/// after a header. Owning the whole buffer and where the bytes start in it
/// lets each be handed on where it lies, instead of copied out.
///
/// It reads as the bytes it holds: two payloads are equal when those are,
/// wherever they start in their buffers.
#[derive(Clone)]
pub struct Payload {
    buffer: Vec<u8>,
    /// Where the bytes start. Never past the end of the buffer.
    start: usize,
}

impl Payload {
    /// The bytes of `buffer` after its first `start`, or none when it has
    /// no more than that.
    #[must_use]
    pub fn after(buffer: Vec<u8>, start: usize) -> Self {
        let start = start.min(buffer.len());
        Self { buffer, start }
    }

    /// The whole buffer, and where in it the bytes start: for whoever hands
    /// the memory on, and what the buffer has to spare after them.
    #[must_use]
    pub fn into_parts(self) -> (Vec<u8>, usize) {
        (self.buffer, self.start)
    }
}

impl From<Vec<u8>> for Payload {
    fn from(buffer: Vec<u8>) -> Self {
        Self { buffer, start: 0 }
    }
}

impl Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // `start` is kept within the buffer, so this cannot fail.
        self.buffer.get(self.start..).unwrap_or_default()
    }
}

impl PartialEq for Payload {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Payload {}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_is_the_bytes_after_its_start_and_lies_where_they_did() {
        let buffer = vec![1, 2, 3, 4, 5];
        let memory = buffer.as_ptr();

        let payload = Payload::after(buffer, 2);

        assert_eq!(*payload, [3, 4, 5]);
        assert_eq!(payload.as_ptr(), memory.wrapping_add(2));
        let (buffer, start) = payload.into_parts();
        assert_eq!((buffer.as_ptr(), start), (memory, 2));
    }

    #[test]
    fn a_start_past_the_end_leaves_no_bytes() {
        let payload = Payload::after(vec![1, 2], 3);

        assert!(payload.is_empty());
        assert_eq!(payload.into_parts().1, 2);
    }

    #[test]
    fn payloads_are_equal_when_their_bytes_are_wherever_they_start() {
        let first = Payload::after(vec![9, 9, 7, 8], 2);
        let second = Payload::from(vec![7, 8]);

        assert_eq!(first, second);
        assert_ne!(first, Payload::from(vec![7]));
        assert_eq!(format!("{first:?}"), "[7, 8]");
    }
}
