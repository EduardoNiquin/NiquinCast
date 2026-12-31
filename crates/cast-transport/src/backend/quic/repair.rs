//! What a sender keeps of the unreliable messages it sent, to send again
//! the fragments its peer asks for.
//!
//! A peer that has heard nothing of a message for a while asks for all it
//! lacks of it, and cannot tell what was lost from what has not left yet.
//! This side can: only what has left is sent again (ADR 0042).
//!
//! A peer is a stranger: what its requests make this side hold and send is
//! bounded. A message is kept for a few round trips after it left, no more than
//! [`MOST_KEPT`] of them and no more than [`KEPT_BYTES`]; it is sent again
//! in answer to no more requests than a receiver of this mapping makes, and
//! never more of it than a request names. Everything sent again leaves
//! through the congestion window, as the messages do.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::assembly::MOST_REQUESTS;
use super::fragment::Request;
use super::line::Violation;

pub(super) const NEVER_SENT: Violation = "the peer asked for a message never sent";
pub(super) const NO_SUCH_FRAGMENT: Violation = "the peer asked for a fragment no message has";

/// Messages kept at once: a second of the fastest streams there are. What they
/// may hold is bounded by [`KEPT_BYTES`].
pub(super) const MOST_KEPT: usize = 256;

/// Bytes of datagrams kept at once: a 4K keyframe several times over.
pub(super) const KEPT_BYTES: usize = 8 * 1024 * 1024;

/// How many requests for one message are answered: as many as a receiver
/// of this mapping makes, and one more for a request that crossed a repair.
const MOST_ANSWERS: u8 = MOST_REQUESTS + 1;

/// The datagrams of the last messages sent.
#[derive(Debug, Default)]
pub(super) struct Kept {
    /// Oldest first.
    messages: VecDeque<Message>,
    bytes: usize,
    /// The number the next message sent will have.
    next: u32,
    /// Whether any message was sent.
    sent_any: bool,
}

#[derive(Debug)]
struct Message {
    number: u32,
    datagrams: Vec<Bytes>,
    /// How many of its datagrams carry data.
    data: usize,
    /// How many of its datagrams have left, in their order.
    left: usize,
    /// When the last of them all left.
    left_at: Option<Instant>,
    answers: u8,
}

impl Kept {
    /// Keeps the datagrams of message `number`, the next one sent, `data`
    /// of which carry data. None of them has left yet.
    pub(super) fn keep(&mut self, number: u32, datagrams: Vec<Bytes>, data: usize) {
        let bytes: usize = datagrams.iter().map(Bytes::len).sum();
        while self.messages.len() >= MOST_KEPT
            || (!self.messages.is_empty() && self.bytes + bytes > KEPT_BYTES)
        {
            self.forget_oldest();
        }
        self.next = number.wrapping_add(1);
        self.sent_any = true;
        if bytes > KEPT_BYTES {
            return;
        }
        self.bytes += bytes;
        self.messages.push_back(Message {
            number,
            datagrams,
            data,
            left: 0,
            left_at: None,
            answers: 0,
        });
    }

    /// Takes note that the next datagram of message `number` left at `now`.
    pub(super) fn left(&mut self, number: u32, now: Instant) {
        // The newest messages are the ones that leave.
        let mut newest_first = self.messages.iter_mut().rev();
        let Some(message) = newest_first.find(|message| message.number == number) else {
            return;
        };
        message.left += 1;
        if message.left == message.datagrams.len() {
            message.left_at = Some(now);
        }
    }

    /// The datagrams that answer `request` at `now`, of those that have
    /// left, when a message that left longer than `keep` ago is no longer
    /// kept. Nothing for a message no longer kept, or asked for more often
    /// than a receiver asks.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that asked for a message never sent,
    /// or for a place past the last fragment of the message.
    pub(super) fn answer(
        &mut self,
        request: &Request,
        now: Instant,
        keep: Duration,
    ) -> Result<Vec<Bytes>, Violation> {
        while self
            .messages
            .front()
            .and_then(|message| message.left_at)
            .is_some_and(|left_at| now.saturating_duration_since(left_at) > keep)
        {
            self.forget_oldest();
        }
        let ahead = self.next.wrapping_sub(request.message);
        if !self.sent_any || ahead == 0 || ahead >= 1 << 31 {
            return Err(NEVER_SENT);
        }
        let Some(message) = self
            .messages
            .iter_mut()
            .find(|message| message.number == request.message)
        else {
            return Ok(Vec::new());
        };
        let total = message.datagrams.len();
        if request
            .places
            .iter()
            .any(|&place| usize::from(place) >= total)
        {
            return Err(NO_SUCH_FRAGMENT);
        }
        if message.answers >= MOST_ANSWERS {
            return Ok(Vec::new());
        }
        // The rest is on its way, and comes without being asked for.
        let left = &message.datagrams[..message.left];
        let again: Vec<Bytes> = if request.places.is_empty() {
            left.iter().take(message.data).cloned().collect()
        } else {
            request
                .places
                .iter()
                .filter_map(|&place| left.get(usize::from(place)).cloned())
                .collect()
        };
        if !again.is_empty() {
            message.answers += 1;
        }
        Ok(again)
    }

    /// Bytes of the datagrams kept.
    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    fn forget_oldest(&mut self) {
        if let Some(oldest) = self.messages.pop_front() {
            self.bytes -= oldest.datagrams.iter().map(Bytes::len).sum::<usize>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: Duration = Duration::from_secs(1);

    fn datagrams(count: u8) -> Vec<Bytes> {
        (0..count)
            .map(|index| Bytes::from(vec![index; 1_000]))
            .collect()
    }

    /// Keeps the datagrams of message `number`, all of which left at `now`.
    fn send(kept: &mut Kept, number: u32, datagrams: Vec<Bytes>, data: usize, now: Instant) {
        let count = datagrams.len();
        kept.keep(number, datagrams, data);
        for _ in 0..count {
            kept.left(number, now);
        }
    }

    fn asking(message: u32, places: &[u16]) -> Request {
        Request {
            message,
            places: places.to_vec(),
        }
    }

    #[test]
    fn the_fragments_asked_for_are_sent_again() {
        let mut kept = Kept::default();
        let now = Instant::now();
        send(&mut kept, 0, datagrams(5), 3, now);

        let answer = kept.answer(&asking(0, &[4, 1]), now, KEEP).unwrap();

        assert_eq!(answer, [datagrams(5)[4].clone(), datagrams(5)[1].clone()]);
    }

    #[test]
    fn a_request_of_no_place_is_answered_with_every_fragment_of_data() {
        let mut kept = Kept::default();
        let now = Instant::now();
        send(&mut kept, 0, datagrams(5), 3, now);

        let answer = kept.answer(&asking(0, &[]), now, KEEP).unwrap();

        assert_eq!(answer, datagrams(5)[..3]);
    }

    #[test]
    fn what_has_not_left_yet_is_not_sent_again() {
        let mut kept = Kept::default();
        let now = Instant::now();
        kept.keep(0, datagrams(5), 4);

        // Nothing left, and none of these counts as an answer.
        for _ in 0..=MOST_ANSWERS {
            assert_eq!(kept.answer(&asking(0, &[]), now, KEEP), Ok(Vec::new()));
        }
        kept.left(0, now);
        kept.left(0, now);

        let whole = kept.answer(&asking(0, &[]), now, KEEP).unwrap();
        assert_eq!(whole, datagrams(5)[..2]);
        let lacking = kept.answer(&asking(0, &[1, 2, 3]), now, KEEP).unwrap();
        assert_eq!(lacking, datagrams(5)[1..2]);
    }

    #[test]
    fn a_message_that_takes_long_to_leave_is_kept_from_when_it_has() {
        let mut kept = Kept::default();
        let start = Instant::now();
        kept.keep(0, datagrams(2), 2);
        kept.left(0, start);

        let long_after = start + 3 * KEEP;
        let leaving = kept.answer(&asking(0, &[0]), long_after, KEEP).unwrap();
        assert_eq!(leaving.len(), 1);

        kept.left(0, long_after);
        let soon = kept.answer(&asking(0, &[0]), long_after + KEEP, KEEP);
        assert_eq!(soon.unwrap().len(), 1);
        let late = long_after + KEEP + Duration::from_millis(1);
        assert_eq!(kept.answer(&asking(0, &[0]), late, KEEP), Ok(Vec::new()));
    }

    #[test]
    fn a_message_is_answered_no_more_often_than_a_receiver_asks() {
        let mut kept = Kept::default();
        let now = Instant::now();
        send(&mut kept, 0, datagrams(2), 1, now);

        for _ in 0..MOST_ANSWERS {
            assert_eq!(kept.answer(&asking(0, &[1]), now, KEEP).unwrap().len(), 1);
        }
        assert_eq!(kept.answer(&asking(0, &[1]), now, KEEP), Ok(Vec::new()));
    }

    #[test]
    fn a_message_no_longer_kept_costs_nothing() {
        let mut kept = Kept::default();
        let start = Instant::now();
        send(&mut kept, 0, datagrams(2), 1, start);
        send(&mut kept, 1, datagrams(2), 1, start + KEEP);

        let later = start + KEEP + Duration::from_millis(1);
        assert_eq!(kept.answer(&asking(0, &[1]), later, KEEP), Ok(Vec::new()));
        assert_eq!(kept.answer(&asking(1, &[1]), later, KEEP).unwrap().len(), 1);
        assert_eq!(kept.bytes(), 2_000);
    }

    #[test]
    fn what_is_kept_is_bounded_in_messages_and_bytes() {
        let mut kept = Kept::default();
        let now = Instant::now();
        let next = u32::try_from(2 * MOST_KEPT).unwrap();
        for number in 0..next {
            send(&mut kept, number, datagrams(10), 10, now);
        }
        assert_eq!(kept.bytes(), MOST_KEPT * 10_000);

        let large = vec![Bytes::from(vec![0; KEPT_BYTES / 2 + 1])];
        send(&mut kept, next, large.clone(), 1, now);
        send(&mut kept, next + 1, large, 1, now);
        assert!(kept.bytes() <= KEPT_BYTES, "{}", kept.bytes());
    }

    #[test]
    fn a_request_for_a_message_never_sent_is_a_violation() {
        let mut kept = Kept::default();
        let now = Instant::now();
        assert_eq!(kept.answer(&asking(0, &[0]), now, KEEP), Err(NEVER_SENT));

        send(&mut kept, 0, datagrams(2), 1, now);
        assert_eq!(kept.answer(&asking(1, &[0]), now, KEEP), Err(NEVER_SENT));
        assert_eq!(kept.answer(&asking(7, &[0]), now, KEEP), Err(NEVER_SENT));
    }

    #[test]
    fn a_request_for_a_fragment_past_the_last_is_a_violation() {
        let mut kept = Kept::default();
        let now = Instant::now();
        send(&mut kept, 0, datagrams(2), 1, now);

        assert_eq!(
            kept.answer(&asking(0, &[2]), now, KEEP),
            Err(NO_SUCH_FRAGMENT)
        );
    }
}
