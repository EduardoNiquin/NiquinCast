//! Whether a program of the host holds the pointer, as games do.
//!
//! No desktop says so. It says that the pointer is not to be seen, and the
//! same of one that was moved to another display, and of one that a player
//! of films hides until it is moved. What tells them apart is a move: asked
//! for a place in the picture, the last two are seen there at once, and one
//! that is held is not.

use std::time::{Duration, Instant};

use super::asked::Asked;

/// How long a pointer that the client moves may stay unseen before it is
/// taken to be held. The program under it hears of the move, shows it, and
/// the desktop says so with its next refresh. A program that takes longer is
/// none the worse for it: the pointer goes on being moved, by how far the
/// hand does.
const PATIENCE: Duration = Duration::from_millis(100);

/// What is known of it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    /// The pointer is to be seen.
    #[default]
    None,
    /// It is not, and why is not known.
    Unseen {
        /// Since when.
        since: Instant,
    },
    /// A program holds it.
    Held,
}

impl Hold {
    /// Takes note that the pointer is not to be seen at `now`. One that is
    /// held stays so.
    pub(super) fn unseen(&mut self, now: Instant) {
        if *self != Self::Held {
            *self = Self::Unseen { since: now };
        }
    }

    /// Takes note that the pointer is to be seen, and says whether it was
    /// held until now.
    pub(super) fn ends(&mut self) -> bool {
        std::mem::take(self) == Self::Held
    }

    /// Whether the pointer turns out at `now` to be held, by what the client
    /// has `asked` for. Says so once.
    pub(super) fn begins(&mut self, asked: &Asked, now: Instant) -> bool {
        let Self::Unseen { since } = *self else {
            return false;
        };
        let begins = asked
            .first_since(since)
            .is_some_and(|asked| now.saturating_duration_since(asked) >= PATIENCE);
        if begins {
            *self = Self::Held;
        }
        begins
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Place, Size};

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const HERE: Place = Place { x: 1, y: 2 };

    fn nothing_asked() -> Asked {
        Asked::on_display_of(Size::new(100, 100))
    }

    #[test]
    fn a_pointer_that_a_move_does_not_bring_back_is_held() {
        let before = Instant::now();
        let start = before + MS;
        let asked = nothing_asked();
        let mut hold = Hold::default();
        // This move is not one that it stayed hidden from.
        asked.add(HERE, before);
        hold.unseen(start);
        assert!(!hold.begins(&asked, start + 10 * PATIENCE), "nobody moved");

        // It counts from the first move, however long the hand goes on.
        let moved = start + 10 * PATIENCE;
        asked.add(HERE, moved);
        asked.add(HERE, moved + PATIENCE / 2);

        assert!(!hold.begins(&asked, moved + PATIENCE * 9 / 10));
        assert!(hold.begins(&asked, moved + PATIENCE));
        assert!(!hold.begins(&asked, moved + PATIENCE), "it was said");
        hold.unseen(moved + PATIENCE);
        assert!(hold.ends());
        assert!(!hold.ends());
    }

    #[test]
    fn a_pointer_that_a_move_brings_back_was_not_held() {
        let start = Instant::now();
        let asked = nothing_asked();
        let mut hold = Hold::default();
        hold.unseen(start);
        asked.add(HERE, start + MS);

        assert!(!hold.ends());

        assert!(!hold.begins(&asked, start + 2 * PATIENCE));
        // Hidden once more, it takes another move to know.
        hold.unseen(start + 2 * PATIENCE);
        assert!(!hold.begins(&asked, start + 4 * PATIENCE));
    }
}
