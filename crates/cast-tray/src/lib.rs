//! The icon by which a user sees, whatever window is open, that others may
//! come in to their machine and who is there.
//!
//! It belongs to the program that lets them in, so that neither can be there
//! without the other. The program says what is to be seen ([`Seen`]); how it
//! is shown, and what its user does there, is for the [`backend`]. See
//! ADR 0073.

pub mod backend;
#[cfg(any(feature = "notificationarea", feature = "statusnotifier"))]
mod picture;

use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Duration;

/// How often to look whether something else is to be seen, and what the user
/// wants. Short enough for a menu to feel answered.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// What the icon says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Whether others may come in and who is there, in a sentence.
    pub text: String,
    /// Whether somebody is there. The icon looks different then.
    pub is_watched: bool,
}

/// What stands in the menu of the icon, below what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    /// To open the window of the program.
    pub open: String,
    /// To let nobody in any more.
    pub stop: String,
}

/// What the user wants, who has used the icon or its menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// To see the window of the program. A desktop may give a token with which
    /// a new window is allowed to come to the front.
    Open(Option<String>),
    /// To let nobody in any more.
    Stop,
}

/// An icon on the desktop. It goes when this is dropped.
pub trait Icon: Send {
    /// Says `seen` from now on.
    fn show(&mut self, seen: &Seen);

    /// Tells the user at once that somebody has come, as `seen` says, also if
    /// they do not look at the icon.
    fn announce(&mut self, seen: &Seen);

    /// Whether the desktop has a place for the icon. One without may get one
    /// later.
    fn has_a_place(&self) -> bool;
}

/// The program that others come in to.
pub trait Signed {
    /// What is to be seen of it now.
    fn seen(&self) -> Seen;
    /// Whether the icon has a place on the desktop, told again and again.
    fn is_shown(&self, is_shown: bool);
    /// Does what its user wants.
    fn wish(&self, wish: Wish);
}

/// Reasons why there is no icon.
#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    /// This build has no way of showing one on this system.
    #[error("this build cannot show an icon on the desktop of this system")]
    Unavailable,
    /// The desktop cannot be spoken to.
    #[error("the desktop shows no icon")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Has `icon` say how it stands with `program`, and that one do what the user
/// wishes there, until `is_over`.
pub fn keep(
    icon: &mut dyn Icon,
    wishes: &Receiver<Wish>,
    program: &dyn Signed,
    is_over: impl Fn() -> bool,
) {
    let mut shown: Option<Seen> = None;
    let mut was_placed = false;
    while !is_over() {
        let seen = program.seen();
        let is_placed = icon.has_a_place();
        let is_new = shown.as_ref() != Some(&seen);
        if is_new {
            icon.show(&seen);
        }
        // Nobody is watched without a sign of it: one whose icon is taken
        // away is told in another way.
        if seen.is_watched && (is_new || (was_placed && !is_placed)) {
            icon.announce(&seen);
        }
        shown = Some(seen);
        was_placed = is_placed;
        program.is_shown(is_placed);
        for wish in wishes.try_iter() {
            program.wish(wish);
        }
        thread::sleep(LOOK_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc;

    use super::*;

    /// An icon that is taken away after some looks, if after any.
    #[derive(Default)]
    struct Remembered {
        shown: Vec<Seen>,
        announced: Vec<Seen>,
        looked: Cell<usize>,
        goes_after: Option<usize>,
    }

    impl Icon for Remembered {
        fn show(&mut self, seen: &Seen) {
            self.shown.push(seen.clone());
        }

        fn announce(&mut self, seen: &Seen) {
            self.announced.push(seen.clone());
        }

        fn has_a_place(&self) -> bool {
            self.looked.set(self.looked.get() + 1);
            self.goes_after
                .is_none_or(|looks| self.looked.get() <= looks)
        }
    }

    /// A program of which something else is to be seen each time.
    struct Played {
        scenes: RefCell<Vec<Seen>>,
        looked: Cell<usize>,
        wished: RefCell<Vec<Wish>>,
        is_shown: Cell<bool>,
    }

    impl Played {
        fn of(scenes: &[Seen]) -> Self {
            Self {
                scenes: RefCell::new(scenes.to_vec()),
                looked: Cell::default(),
                wished: RefCell::default(),
                is_shown: Cell::default(),
            }
        }
    }

    impl Signed for Played {
        fn seen(&self) -> Seen {
            self.looked.set(self.looked.get() + 1);
            self.scenes.borrow_mut().remove(0)
        }

        fn is_shown(&self, is_shown: bool) {
            self.is_shown.set(is_shown);
        }

        fn wish(&self, wish: Wish) {
            self.wished.borrow_mut().push(wish);
        }
    }

    fn seen(text: &str, is_watched: bool) -> Seen {
        Seen {
            text: text.to_owned(),
            is_watched,
        }
    }

    #[test]
    fn an_icon_says_what_changes_and_announces_who_comes() {
        let nobody = seen("nobody", false);
        let [one, other] = ["one", "other"].map(|who| seen(who, true));
        let scenes = [&nobody, &nobody, &one, &one, &other, &nobody].map(Clone::clone);
        let program = Played::of(&scenes);
        let mut icon = Remembered::default();
        let (wish, wishes) = mpsc::channel();
        wish.send(Wish::Open(None)).unwrap();
        wish.send(Wish::Stop).unwrap();

        keep(&mut icon, &wishes, &program, || program.looked.get() == 6);

        let changes = [&nobody, &one, &other, &nobody].map(Clone::clone);
        assert_eq!(icon.shown, changes);
        assert_eq!(icon.announced, [one, other]);
        assert_eq!(*program.wished.borrow(), [Wish::Open(None), Wish::Stop]);
        assert!(program.is_shown.get());
    }

    #[test]
    fn who_is_watched_is_told_again_when_the_icon_is_taken_away() {
        let one = seen("one", true);
        let program = Played::of(&[&one; 4].map(Clone::clone));
        let mut icon = Remembered {
            goes_after: Some(2),
            ..Remembered::default()
        };
        let (_wish, wishes) = mpsc::channel();

        keep(&mut icon, &wishes, &program, || program.looked.get() == 4);

        assert_eq!(icon.shown.len(), 1);
        assert_eq!(icon.announced, [one.clone(), one]);
        assert!(!program.is_shown.get());
    }
}
