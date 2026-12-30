//! What the keys pressed in the window ask of the client itself.
//!
//! Such keys are chords: they count with Ctrl, Alt and Shift held, all
//! three, which few programs use, and they never reach the host. Neither
//! does any other key pressed with those three: one that was meant for the
//! client, and missed, must not do something on the host instead.

use sdl3::keyboard::{Mod, Scancode};

/// What a chord asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    /// To cover the whole display, or no longer.
    FullScreen,
    /// To show the report over the picture, or no longer.
    Report,
    /// To see the next display of the host.
    NextDisplay,
    /// To close the window.
    Close,
}

impl Command {
    /// What `key` asks for while `held` are down, if it asks for anything.
    ///
    /// A key is told by its place on the keyboard, the one that has the
    /// letter on an American one, so that a chord is the same whatever the
    /// layout, also one without such letters.
    pub(super) fn of(key: Scancode, held: Mod) -> Option<Self> {
        if !is_kept(key, held) {
            return None;
        }
        match key {
            Scancode::F => Some(Self::FullScreen),
            Scancode::S => Some(Self::Report),
            Scancode::D => Some(Self::NextDisplay),
            Scancode::Q => Some(Self::Close),
            _ => None,
        }
    }
}

/// Whether `key`, pressed while `held` are down, stays with the client.
///
/// Ctrl, Alt and Shift themselves do not, though the last of them comes with
/// all three down: the host is to know them for what the mouse does.
pub(super) fn is_kept(key: Scancode, held: Mod) -> bool {
    let modifiers = [
        Mod::LCTRLMOD | Mod::RCTRLMOD,
        Mod::LALTMOD | Mod::RALTMOD,
        Mod::LSHIFTMOD | Mod::RSHIFTMOD,
    ];
    let is_one_of_them = matches!(
        key,
        Scancode::LCtrl
            | Scancode::RCtrl
            | Scancode::LAlt
            | Scancode::RAlt
            | Scancode::LShift
            | Scancode::RShift
    );
    !is_one_of_them && modifiers.iter().all(|&either| held.intersects(either))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Mod = Mod::LCTRLMOD.union(Mod::LALTMOD).union(Mod::LSHIFTMOD);

    #[test]
    fn a_chord_gives_its_command() {
        assert_eq!(Command::of(Scancode::F, LEFT), Some(Command::FullScreen));
        assert_eq!(Command::of(Scancode::S, LEFT), Some(Command::Report));
        assert_eq!(Command::of(Scancode::D, LEFT), Some(Command::NextDisplay));
        assert_eq!(Command::of(Scancode::Q, LEFT), Some(Command::Close));
        assert_eq!(Command::of(Scancode::A, LEFT), None);
    }

    #[test]
    fn a_key_gives_no_command_unless_all_three_modifiers_are_held() {
        for missing in [Mod::LCTRLMOD, Mod::LALTMOD, Mod::LSHIFTMOD] {
            let held = LEFT.difference(missing);
            assert_eq!(Command::of(Scancode::Q, held), None, "without {missing:?}");
        }
        assert_eq!(Command::of(Scancode::Q, Mod::NOMOD), None);
    }

    #[test]
    fn the_modifiers_of_either_side_count_and_the_locks_do_not_matter() {
        let right = Mod::RCTRLMOD | Mod::RALTMOD | Mod::RSHIFTMOD;
        let locks = Mod::NUMMOD | Mod::CAPSMOD;

        for held in [
            right,
            LEFT | locks,
            Mod::LCTRLMOD | Mod::RALTMOD | Mod::RSHIFTMOD,
        ] {
            assert_eq!(Command::of(Scancode::Q, held), Some(Command::Close));
        }
    }
}
