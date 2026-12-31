//! Presentation of decoded frames, and what the user does to them.

pub mod backend;

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use cast_frame::{Frame, Input, PadSlot, PointerNews, Rumble};

/// A surface that shows frames to the user.
///
/// A renderer is used on the thread that made it and stays there: a window
/// belongs to one thread, on most systems the first of the program.
pub trait Renderer {
    /// Presents `frame`, replacing the one shown before.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the frame cannot be presented.
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError>;

    /// Lets the surface react to what the user and the system did to it
    /// since the last call, and says whether it is still open.
    ///
    /// It has to be called many times a second, also while no frame arrives:
    /// a window that nobody attends to stops answering, and the system takes
    /// its program for a hung one.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the surface fails.
    fn attend(&mut self) -> Result<SurfaceState, RenderError>;

    /// Shows `caption` next to the picture, in place of the one before: a
    /// line that says how the stream is doing.
    ///
    /// A surface with no place for a line of text shows none, and that is
    /// what a renderer does unless it says otherwise.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the surface fails.
    fn caption(&mut self, _caption: &str) -> Result<(), RenderError> {
        Ok(())
    }

    /// Shows `notice` to the user, until the next frame is presented: what
    /// they have to know while there is no picture, or when no more will
    /// come. Says whether they can see it.
    ///
    /// Nobody looks at a surface that is not a window, and that is what a
    /// renderer says unless it says otherwise.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the surface fails.
    fn notice(&mut self, _notice: &str) -> Result<bool, RenderError> {
        Ok(false)
    }

    /// What the user did next to the picture, in the order they did it, as
    /// far as [`attend`](Self::attend) has learned: none once everything
    /// was handed out. What is not asked for before `attend` is called
    /// again is forgotten.
    ///
    /// What the user does elsewhere is not told, such as a click beside the
    /// picture. A key that is held down is told once, however often the
    /// system repeats it. Whatever went down comes up again: once the user
    /// lets go of it, or with [`Input::LetGo`] when they turn to something
    /// else, and the surface no longer learns what they do.
    ///
    /// None where nobody can do anything to the picture, and that is what a
    /// renderer says unless it says otherwise.
    fn input(&mut self) -> Option<Input> {
        None
    }

    /// Takes note of whether what the user does here controls the host,
    /// which it does not until this says so.
    ///
    /// While it does, a surface shows the pointer of this machine over the
    /// picture as [`host_pointer`](Self::host_pointer) says, and may take
    /// for the host the keys that the system of this machine keeps for
    /// itself. The gamepads of this machine are told from then on, those
    /// that are plugged in already first.
    fn controls_host(&mut self, _controls: bool) {}

    /// Takes note of what became of the pointer of the host, which is no
    /// part of the picture once this was called.
    ///
    /// Over the picture of a host it controls, a surface gives the pointer
    /// of this machine the looks of that of the host, so that it follows the
    /// hand at once: it is where the host moves its own to. A pointer that
    /// is said to be at a place was moved there by something else: it is
    /// shown there, as part of the picture, until the user moves it or it is
    /// said to follow them. So it always is for one that only watches.
    ///
    /// One that is said to be held is not to be seen, and stays where it is
    /// whatever the hand does. Until it is said to be at a place, a surface
    /// that has the focus holds the mouse of this machine too, where it can,
    /// and tells with [`input`](Self::input) how far it is moved
    /// ([`Input::Motion`]) instead of where it points. Then the pointer of
    /// this machine comes out at that place.
    ///
    /// Until this is called the pointer of the host is part of the picture,
    /// and that of this machine is hidden over it while it controls the
    /// host: two would be seen.
    fn host_pointer(&mut self, _news: PointerNews) {}

    /// Has the gamepad that was told as `slot` rumble like this from now on,
    /// if it is still there and can. It rests by itself unless it is told
    /// again within two seconds.
    fn rumble(&mut self, _slot: PadSlot, _rumble: Rumble) {}

    /// When the frames presented so far reached the screen, as far as the
    /// system says. It learns of them some time after `present` has
    /// returned: a frame waits there for a refresh of the display.
    ///
    /// Frames are counted in the order they were presented, from 1: every
    /// call to `present` that succeeded is one.
    ///
    /// A surface whose system does not say is [`OnScreen::Untold`], and that
    /// is what a renderer is unless it says otherwise.
    fn on_screen(&mut self) -> OnScreen {
        OnScreen::Untold
    }

    /// When to present the next frame for it to reach the screen soonest
    /// and be the newest there is by then: the latest moment, from `now`
    /// on, at which a frame presented is still shown at the next refresh
    /// of the display it can make.
    ///
    /// None where one moment is as good as another: the surface does not
    /// wait for the display, or its system does not say when the display
    /// refreshes. A frame is then best presented as soon as it is ready,
    /// and that is what a renderer says unless it says otherwise.
    fn next_handover(&mut self, _now: Instant) -> Option<Instant> {
        None
    }

    /// How often the display that the surface is on refreshes, in whole times
    /// a second: more frames than that are not seen. It may be another number
    /// at every call, as the surface goes from one display to the next.
    ///
    /// None where nothing is shown on a display, or its system does not say,
    /// and that is what a renderer says unless it says otherwise.
    fn refresh_rate(&self) -> Option<NonZeroU16> {
        None
    }
}

/// What a renderer knows of when its frames reached the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnScreen {
    /// The system does not say. A frame is as far as anyone can tell once
    /// `present` has returned.
    Untold,
    /// The system says. Of the frames it said reached the screen, the
    /// newest; none yet.
    Told(Option<Shown>),
}

/// A frame that reached the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// Which frame: how many had been presented when it was, itself
    /// included.
    pub frame: u64,
    /// When the refresh of the display that began to show it came.
    pub at: Instant,
    /// How long a refresh of the display lasts, if the system says.
    pub every: Option<Duration>,
}

/// What became of a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceState {
    /// It is there to show frames.
    Open,
    /// The user closed it. Every later call reports the same.
    Closed,
}

/// Reasons why presentation can fail.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// The graphics backend reported a failure.
    #[error("the render backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
