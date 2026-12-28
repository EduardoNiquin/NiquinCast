//! The long-term references of a stream: frames the encoder keeps to refer
//! back to until it is told to keep others in their place.
//!
//! They are the way back from a lost frame that Media Foundation has: an
//! encoder is told which of them the next frame may refer to, and that
//! frame then depends on nothing else.
//!
//! An encoder marks the first frames from a keyframe on by itself, one for
//! each place it has (`CODECAPI_AVEncVideoLTRBufferControl`). From then on
//! it marks those it is told to.

use std::collections::VecDeque;
use std::time::Duration;

/// How many long-term references an encoder is asked to keep: two, so that
/// while the newer one is too new to be of use, the older one is there.
pub(super) const PLACES: u32 = 2;

/// Frames from one long-term reference to the next. The older of two is
/// then half a second to a second old at 60 frames a second, more than a
/// client takes to say what it lacks on any path a stream is of use on.
const APART: u64 = 30;

/// What an encoder is told before it is given a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// Keep the frame made of the picture in this place.
    Keep(u32),
    /// Refer to nothing made before but what is kept in these places, a bit
    /// for each, the lowest for the first.
    ReferOnlyTo(u32),
}

/// The frames of a stream that an encoder may still refer to, as far as a
/// lost one can be left out of them.
#[derive(Debug, Default)]
pub(super) struct References {
    /// The number of the frame in each place.
    places: [Option<u64>; PLACES as usize],
    /// How many places the encoder has filled by itself since the last
    /// keyframe.
    filled: usize,
    /// The number of the newest long-term reference.
    newest: u64,
    /// Every frame since the oldest long-term reference: when it is shown,
    /// and its number.
    recent: VecDeque<(Duration, u64)>,
    /// Whether the next frame is to leave lost ones out.
    leaves_out: bool,
}

impl References {
    /// What to tell the encoder before it is given picture `number`, if
    /// anything.
    pub(super) fn order_for(&self, number: u64) -> Option<Order> {
        if self.leaves_out {
            let kept = (0..PLACES).zip(self.places);
            return Some(Order::ReferOnlyTo(
                kept.filter(|(_, held)| held.is_some())
                    .fold(0, |places, (place, _)| places | 1 << place),
            ));
        }
        if self.filled < self.places.len() {
            return None;
        }
        // An empty place is filled at once. Otherwise the oldest goes.
        let (place, held) = (0..PLACES).zip(self.places).min_by_key(|(_, held)| *held)?;
        let is_due = held.is_none() || number.saturating_sub(self.newest) >= APART;
        is_due.then_some(Order::Keep(place))
    }

    /// Takes note of frame `number`, shown at `pts`, which the encoder made
    /// after it was told `order`.
    pub(super) fn made(
        &mut self,
        number: u64,
        pts: Duration,
        keyframe: bool,
        order: Option<Order>,
    ) {
        if keyframe {
            *self = Self::default();
        }
        self.recent.push_back((pts, number));
        let place = match order {
            // A keyframe leaves nothing of what was before it, and the
            // places are filled anew from the first on.
            _ if self.filled < self.places.len() => {
                self.filled += 1;
                Some(self.filled - 1)
            }
            Some(Order::Keep(place)) => usize::try_from(place).ok(),
            Some(Order::ReferOnlyTo(_)) => {
                self.leaves_out = false;
                None
            }
            None => None,
        };
        if let Some(held) = place.and_then(|place| self.places.get_mut(place)) {
            *held = Some(number);
            self.newest = number;
        }
        // A frame older than every reference cannot be left out.
        if let Some(oldest) = self.places.iter().flatten().min() {
            while self.recent.front().is_some_and(|(_, made)| made < oldest) {
                self.recent.pop_front();
            }
        }
    }

    /// Leaves the frame shown at `lost` and those made after it out of what
    /// the next frame refers to. Returns whether it can: whether a
    /// long-term reference made before them is still there.
    pub(super) fn forget(&mut self, lost: Duration) -> bool {
        let Some(at) = self.recent.iter().position(|(pts, _)| *pts == lost) else {
            return false;
        };
        let (_, first_lost) = self.recent[at];
        let is_whole = |held: &u64| *held < first_lost;
        if !self.places.iter().flatten().any(is_whole) {
            return false;
        }
        for held in &mut self.places {
            *held = held.filter(is_whole);
        }
        self.recent.truncate(at);
        // The encoder is not told to fill what was not yet filled: that is
        // now for this side to do.
        self.filled = self.places.len();
        self.leaves_out = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts_of(number: u64) -> Duration {
        Duration::from_millis(16 * number)
    }

    /// Makes the frames `numbers`, the ones in `keyframes` as such, and
    /// returns what the encoder was told before each that it was told
    /// anything before.
    fn make(
        references: &mut References,
        numbers: std::ops::Range<u64>,
        keyframes: &[u64],
    ) -> Vec<(u64, Order)> {
        let mut told = Vec::new();
        for number in numbers {
            let order = references.order_for(number);
            told.extend(order.map(|order| (number, order)));
            references.made(number, pts_of(number), keyframes.contains(&number), order);
        }
        told
    }

    #[test]
    fn the_places_take_turns_after_the_encoder_has_filled_them() {
        let mut references = References::default();

        let told = make(&mut references, 0..100, &[0]);

        // Frames 0 and 1 are marked by the encoder itself.
        assert_eq!(
            told,
            [
                (31, Order::Keep(0)),
                (61, Order::Keep(1)),
                (91, Order::Keep(0))
            ]
        );
        assert_eq!(references.places, [Some(91), Some(61)]);
    }

    #[test]
    fn the_frame_after_a_loss_refers_only_to_what_was_kept_before_it() {
        let mut references = References::default();
        make(&mut references, 0..70, &[0]);
        assert_eq!(references.places, [Some(31), Some(61)]);

        // The newer reference was lost too, or came after what was.
        assert!(references.forget(pts_of(50)));
        let told = make(&mut references, 70..102, &[]);

        assert_eq!(
            told,
            [
                (70, Order::ReferOnlyTo(0b01)),
                // The place that was lost is filled as soon as may be.
                (71, Order::Keep(1)),
                (101, Order::Keep(0))
            ]
        );
    }

    #[test]
    fn a_loss_after_both_references_leaves_both() {
        let mut references = References::default();
        make(&mut references, 0..70, &[0]);

        assert!(references.forget(pts_of(65)));

        assert_eq!(references.order_for(70), Some(Order::ReferOnlyTo(0b11)));
    }

    #[test]
    fn a_loss_with_no_reference_before_it_is_not_mended() {
        let mut references = References::default();
        assert!(!references.forget(pts_of(0)), "before the first frame");
        make(&mut references, 0..70, &[0]);

        // The older reference itself, frames before it, and one never made.
        for lost in [31, 30, 3, 500] {
            assert!(!references.forget(pts_of(lost)), "frame {lost}");
        }
        assert_eq!(references.order_for(70), None);
        assert!(references.forget(pts_of(32)));
        // What was left out is no longer there to leave out.
        assert!(!references.forget(pts_of(40)));
    }

    #[test]
    fn a_loss_right_after_a_keyframe_goes_back_to_the_keyframe() {
        let mut references = References::default();
        make(&mut references, 0..1, &[0]);
        make(&mut references, 1..3, &[]);

        assert!(references.forget(pts_of(1)));

        assert_eq!(references.order_for(3), Some(Order::ReferOnlyTo(0b01)));
    }

    #[test]
    fn a_second_loss_before_the_next_frame_goes_further_back() {
        let mut references = References::default();
        make(&mut references, 0..70, &[0]);

        assert!(references.forget(pts_of(65)));
        assert!(references.forget(pts_of(60)));

        assert_eq!(references.order_for(70), Some(Order::ReferOnlyTo(0b01)));
    }

    #[test]
    fn a_keyframe_leaves_nothing_of_what_was_before_it() {
        let mut references = References::default();
        make(&mut references, 0..70, &[0]);
        assert!(references.forget(pts_of(65)));

        // A keyframe that was asked for came instead of what was planned.
        make(&mut references, 70..75, &[70]);

        assert_eq!(references.places, [Some(70), Some(71)]);
        assert_eq!(references.order_for(75), None);
        assert!(!references.forget(pts_of(70)));
        assert!(references.forget(pts_of(72)));
    }

    #[test]
    fn a_long_stream_remembers_no_more_than_it_can_use() {
        let mut references = References::default();

        make(&mut references, 0..100_000, &[0]);

        assert!(references.recent.len() <= 61, "{}", references.recent.len());
    }
}
