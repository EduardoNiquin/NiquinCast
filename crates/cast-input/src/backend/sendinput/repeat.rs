//! A key that is held, said again and again.
//!
//! It is the keyboard that repeats a key, and not Windows: one that a
//! program holds down is said once and no more.

use std::time::{Duration, Instant};

use cast_frame::Switch;

use super::event::{Contact, Stroke};

/// How the keyboard of a user repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rhythm {
    /// From when a key goes down until it is said again.
    delay: Duration,
    /// From then on, between one time and the next.
    interval: Duration,
}

impl Rhythm {
    /// The rhythm of the settings of Windows: a `delay` of 0 for 250 ms to 3
    /// for a second, and a `speed` of 0 for 2.5 times a second to 31 for 30.
    pub(super) fn of(delay: u32, speed: u32) -> Self {
        Self {
            delay: Duration::from_millis(250) * (delay.min(3) + 1),
            // One part in 31 of the way from 2.5 to 30 for each step.
            interval: Duration::from_secs(62) / (155 + 55 * speed.min(31)),
        }
    }
}

/// The key that is repeated: as on a keyboard, the one that went down last.
#[derive(Debug, Clone, Copy)]
pub(super) struct Repeat {
    switch: Switch,
    contact: Contact,
    due: Instant,
}

impl Repeat {
    /// What there is to repeat of `contact`, which went down at `now` for
    /// `switch`. A button says nothing while it is held, and neither does
    /// the pause key.
    pub(super) fn of(
        switch: Switch,
        contact: Contact,
        rhythm: Rhythm,
        now: Instant,
    ) -> Option<Self> {
        matches!(contact, Contact::Key(Stroke::Scan { .. })).then(|| Self {
            switch,
            contact,
            due: now + rhythm.delay,
        })
    }

    pub(super) fn is_of(&self, switch: Switch) -> bool {
        self.switch == switch
    }

    /// When it is to be said next.
    pub(super) const fn due(&self) -> Instant {
        self.due
    }

    /// What to say at `now`, if it is due. What there was no time to say is
    /// left out.
    pub(super) fn take(&mut self, rhythm: Rhythm, now: Instant) -> Option<Contact> {
        if now < self.due {
            return None;
        }
        let next = self.due + rhythm.interval;
        self.due = if next < now {
            now + rhythm.interval
        } else {
            next
        };
        Some(self.contact)
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Button, Key};

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const KEY: Switch = Switch::Key(Key(0x04));
    const CONTACT: Contact = Contact::Key(Stroke::Scan {
        code: 0x1E,
        extended: false,
    });

    #[test]
    fn the_settings_of_windows_go_from_slow_to_fast() {
        let rhythm = |delay, interval| Rhythm { delay, interval };

        assert_eq!(Rhythm::of(0, 0), rhythm(250 * MS, 400 * MS));
        assert_eq!(
            Rhythm::of(3, 31),
            rhythm(1_000 * MS, Duration::from_secs(1) / 30)
        );
        assert_eq!(Rhythm::of(9, 99), Rhythm::of(3, 31));
    }

    #[test]
    fn a_key_is_said_after_a_delay_and_then_evenly() {
        let rhythm = Rhythm::of(1, 0);
        let start = Instant::now();
        let mut repeat = Repeat::of(KEY, CONTACT, rhythm, start).unwrap();

        assert_eq!(repeat.take(rhythm, start + 499 * MS), None);
        // Late, which does not make the next one late.
        assert_eq!(repeat.take(rhythm, start + 520 * MS), Some(CONTACT));
        assert_eq!(repeat.take(rhythm, start + 899 * MS), None);
        assert_eq!(repeat.take(rhythm, start + 900 * MS), Some(CONTACT));
    }

    #[test]
    fn what_there_was_no_time_to_say_is_left_out() {
        let rhythm = Rhythm::of(0, 31);
        let start = Instant::now();
        let mut repeat = Repeat::of(KEY, CONTACT, rhythm, start).unwrap();
        let much_later = start + 5_000 * MS;

        let mut said = 0;
        while said < 100 && repeat.take(rhythm, much_later).is_some() {
            said += 1;
        }

        assert_eq!(said, 1);
    }

    #[test]
    fn buttons_and_the_pause_key_are_not_repeated() {
        let (rhythm, now) = (Rhythm::of(0, 0), Instant::now());

        for (switch, contact) in [
            (Switch::Button(Button::Left), Contact::Button(Button::Left)),
            (Switch::Key(Key(0x48)), Contact::Key(Stroke::Pause)),
        ] {
            assert!(Repeat::of(switch, contact, rhythm, now).is_none());
        }
    }
}
