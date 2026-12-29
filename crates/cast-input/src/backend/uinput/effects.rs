//! The effects that games have a gamepad play.
//!
//! A game leaves an effect with the gamepad, which says how strongly and for
//! how long it rumbles, and later has it played. When it starts and ends is
//! for the gamepad to see to.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cast_frame::Rumble;

/// The most effects a gamepad holds, as many as one with a driver of the
/// kernel's. The kernel turns away any beyond.
pub(super) const MOST: u32 = 16;

/// How a gamepad rumbles for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Effect {
    pub(super) rumble: Rumble,
    /// How long it stays still first, each time.
    pub(super) delay: Duration,
    /// How long it rumbles then: for ever if this is nothing.
    pub(super) length: Duration,
}

/// The effects a gamepad holds, by the numbers the kernel gives them.
#[derive(Debug, Default)]
pub(super) struct Effects(BTreeMap<u16, Held>);

#[derive(Debug)]
struct Held {
    effect: Effect,
    playing: Option<Playing>,
}

#[derive(Debug, Clone, Copy)]
struct Playing {
    since: Instant,
    /// How many times it is played, one after another.
    times: u32,
}

impl Effects {
    /// Takes `effect` as number `id`, in place of the one before it. If that
    /// one is played, this one is from `now` on.
    pub(super) fn put(&mut self, id: u16, effect: Effect, now: Instant) {
        let playing = self.0.get(&id).and_then(|held| held.playing);
        let playing = playing.map(|Playing { times, .. }| Playing { since: now, times });
        self.0.insert(id, Held { effect, playing });
    }

    pub(super) fn erase(&mut self, id: u16) {
        self.0.remove(&id);
    }

    /// Plays number `id` as many `times` from `now` on, or no longer if that
    /// is none.
    pub(super) fn play(&mut self, id: u16, times: i32, now: Instant) {
        if let Some(held) = self.0.get_mut(&id) {
            held.playing = u32::try_from(times)
                .ok()
                .filter(|&times| times > 0)
                .map(|times| Playing { since: now, times });
        }
    }

    /// How strongly the gamepad rumbles at `now`: as all that is played does
    /// together.
    pub(super) fn rumble(&self, now: Instant) -> Rumble {
        let felt = self.0.values().filter(|held| held.is_felt(now));
        felt.fold(Rumble::default(), |sum, held| Rumble {
            strong: sum.strong.saturating_add(held.effect.rumble.strong),
            weak: sum.weak.saturating_add(held.effect.rumble.weak),
        })
    }

    /// When that changes next, if it does by itself.
    pub(super) fn change_after(&self, now: Instant) -> Option<Instant> {
        self.0
            .values()
            .filter_map(|held| held.change_after(now))
            .min()
    }
}

impl Held {
    fn is_felt(&self, now: Instant) -> bool {
        self.phase(now).is_some_and(|(felt, _)| felt)
    }

    fn change_after(&self, now: Instant) -> Option<Instant> {
        self.phase(now)?.1
    }

    /// Whether the effect is felt at `now` and until when that stays so, if
    /// it does not for ever. None when it is not played, or no longer.
    fn phase(&self, now: Instant) -> Option<(bool, Option<Instant>)> {
        let Playing { since, times } = self.playing?;
        let Effect { delay, length, .. } = self.effect;
        let elapsed = now.saturating_duration_since(since);
        if length.is_zero() {
            return Some(if elapsed < delay {
                (false, Some(since + delay))
            } else {
                (true, None)
            });
        }
        let once = delay + length;
        let played = u32::try_from(elapsed.as_nanos() / once.as_nanos()).unwrap_or(u32::MAX);
        if played >= times {
            return None;
        }
        let begun = since + once * played;
        let felt_from = begun + delay;
        Some(if now < felt_from {
            (false, Some(felt_from))
        } else {
            (true, Some(begun + once))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    const STRONG: Rumble = Rumble {
        strong: 0xC000,
        weak: 0,
    };

    fn lasting(length: Duration) -> Effect {
        Effect {
            rumble: STRONG,
            delay: Duration::ZERO,
            length,
        }
    }

    /// The moments, in milliseconds from `start`, at which what is felt
    /// changes, and whether it is felt from then on.
    fn changes(effects: &Effects, start: Instant) -> Vec<(u128, bool)> {
        let mut now = start;
        let mut changes = Vec::new();
        for _ in 0..20 {
            let felt = !effects.rumble(now).is_still();
            changes.push(((now - start).as_millis(), felt));
            match effects.change_after(now) {
                Some(next) => now = next,
                None => return changes,
            }
        }
        panic!("it goes on changing: {changes:?}");
    }

    #[test]
    fn an_effect_is_felt_only_once_it_is_played_and_for_as_long_as_it_lasts() {
        let start = Instant::now();
        let mut effects = Effects::default();

        effects.put(3, lasting(200 * MS), start);
        assert_eq!(changes(&effects, start), [(0, false)]);
        effects.play(3, 1, start);

        assert_eq!(effects.rumble(start), STRONG);
        assert_eq!(changes(&effects, start), [(0, true), (200, false)]);
    }

    #[test]
    fn an_effect_waits_first_and_is_played_as_often_as_it_is_asked_for() {
        let start = Instant::now();
        let mut effects = Effects::default();
        let effect = Effect {
            delay: 50 * MS,
            ..lasting(100 * MS)
        };

        effects.put(0, effect, start);
        effects.play(0, 2, start);

        let expected = [
            (0, false),
            (50, true),
            (150, false),
            (200, true),
            (300, false),
        ];
        assert_eq!(changes(&effects, start), expected);
    }

    #[test]
    fn an_effect_without_an_end_is_felt_until_it_is_stopped_or_erased() {
        let start = Instant::now();
        let much_later = start + Duration::from_secs(3_600);
        let end_it: [fn(&mut Effects, Instant); 2] = [
            |effects, now| effects.play(1, 0, now),
            |effects, _| effects.erase(1),
        ];

        for end in end_it {
            let mut effects = Effects::default();
            effects.put(1, lasting(Duration::ZERO), start);
            effects.play(1, 1, start);
            assert_eq!(effects.change_after(start), None);
            assert_eq!(effects.rumble(much_later), STRONG);

            end(&mut effects, much_later);

            assert!(effects.rumble(much_later).is_still());
        }
    }

    #[test]
    fn effects_played_together_add_up_to_no_more_than_there_is() {
        let start = Instant::now();
        let mut effects = Effects::default();
        let weak = Effect {
            rumble: Rumble {
                strong: 0x8000,
                weak: 5,
            },
            ..lasting(10 * MS)
        };

        effects.put(0, lasting(20 * MS), start);
        effects.put(1, weak, start);
        effects.play(0, 1, start);
        effects.play(1, 1, start);

        let both = Rumble {
            strong: u16::MAX,
            weak: 5,
        };
        assert_eq!(effects.rumble(start), both);
        assert_eq!(effects.change_after(start), Some(start + 10 * MS));
        assert_eq!(effects.rumble(start + 10 * MS), STRONG);
    }

    #[test]
    fn an_effect_put_in_the_place_of_one_that_is_played_goes_on_from_there() {
        let start = Instant::now();
        let mut effects = Effects::default();
        effects.put(0, lasting(100 * MS), start);
        effects.play(0, 1, start);

        let later = start + 90 * MS;
        effects.put(0, lasting(100 * MS), later);

        assert_eq!(effects.change_after(later), Some(later + 100 * MS));
    }

    #[test]
    fn what_was_never_put_cannot_be_played() {
        let start = Instant::now();
        let mut effects = Effects::default();

        effects.play(7, 1, start);
        effects.erase(7);

        assert!(effects.rumble(start).is_still());
    }
}
