//! What a window does when its graphics card is reset.
//!
//! On Windows the system resets a card whose driver hangs or is replaced.
//! SDL then opens it anew, says so, and has forgotten every texture. What was
//! being drawn at that moment fails first, before the window has heard of it.

use std::time::{Duration, Instant};

use sdl3::EventSubsystem;
use sdl3::event::{Event, EventType};

/// How long after a reset a frame may still not be shown: those that were
/// decoded on the card as it was are gone with it, and a decoder takes a
/// moment to find that out.
const PATIENCE: Duration = Duration::from_secs(5);

/// How many events are looked through for one of a reset: as many as SDL
/// keeps.
const MOST_EVENTS: u32 = 65_535;

/// Whether the card of a window was reset.
pub(super) struct Reset {
    events: EventSubsystem,
    /// When it was last heard to be.
    last: Option<Instant>,
}

impl Reset {
    pub(super) const fn new(events: EventSubsystem) -> Self {
        Self { events, last: None }
    }

    /// Whether SDL has said that the card was reset, which nobody has heard
    /// yet. To be asked at `now`, when drawing failed. It is not said again.
    fn has_come(&mut self, now: Instant) -> bool {
        let said: Vec<Event> = self.events.peek_events(MOST_EVENTS);
        let has_come = said
            .iter()
            .any(|event| matches!(event, Event::RenderDeviceReset { .. }));
        if has_come {
            self.events.flush_event(EventType::RenderDeviceReset);
            self.came(now);
        }
        has_come
    }

    /// Whether the card was reset, once SDL has had the chance to find out.
    /// With Direct3D it only looks when it presents: what it draws with before
    /// that fails without a word. So `present` is called if nothing was said,
    /// unless a reset is why drawing fails already.
    pub(super) fn is_found_by(&mut self, present: impl FnOnce(), now: Instant) -> bool {
        if self.has_come(now) {
            return true;
        }
        if self.excuses(now) {
            return false;
        }
        present();
        self.has_come(now)
    }

    /// Takes note that the card was reset, as was heard at `now`.
    pub(super) fn came(&mut self, now: Instant) {
        tracing::warn!("the graphics card was reset: what it held is made anew");
        self.last = Some(now);
    }

    /// Whether that is why a frame could not be shown at `now`.
    pub(super) fn excuses(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|last| now.saturating_duration_since(last) < PATIENCE)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use cast_frame::{Place, PointerNews, PointerShape, Size};
    use sdl3::sys::events::{SDL_EVENT_RENDER_DEVICE_RESET, SDL_Event, SDL_PushEvent};

    use super::super::tests::{InMemory, RED, WHITE, quarters};
    use super::*;
    use crate::Renderer;

    /// Has SDL say that the card of `_renderer` was reset.
    #[allow(
        unsafe_code,
        reason = "the bindings push no event of this kind themselves"
    )]
    pub(in super::super) fn say_so(_renderer: &InMemory) {
        let mut event = SDL_Event::default();
        event.r#type = SDL_EVENT_RENDER_DEVICE_RESET.0;
        // SAFETY: SDL runs for as long as the renderer lives, and copies the
        // event, of which nothing but the kind is read.
        assert!(unsafe { SDL_PushEvent(&raw mut event) });
    }

    #[test]
    fn a_window_whose_card_was_reset_shows_the_next_frame() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let red = quarters(Size::new(16, 9), [RED; 4], 0);
        let dot = PointerShape::new(Size::new(8, 8), (0, 0), vec![255; 256]).unwrap();
        renderer.host_pointer(PointerNews::Looks(dot));
        renderer.host_pointer(PointerNews::At(Place { x: 0, y: 0 }));
        renderer.present(&red).unwrap();
        assert_eq!(renderer.shown().at(1, 1), WHITE, "the pointer");

        say_so(&renderer);
        renderer.attend().unwrap();

        // Nothing that the card held is drawn from any more.
        assert!(renderer.picture.is_none());
        assert_ne!(renderer.shown().at(40, 30), RED);
        renderer.present(&red).unwrap();
        assert_eq!(renderer.shown().at(40, 30), RED);
        assert_eq!(renderer.shown().at(1, 1), WHITE, "the pointer");
    }

    #[test]
    fn a_reset_that_only_presenting_finds_is_found() {
        let renderer = InMemory::with_window(Size::new(64, 36));
        let mut reset = Reset::new(renderer.reset.events.clone());
        let now = Instant::now();

        assert!(!reset.is_found_by(|| (), now), "nothing was wrong");
        assert!(reset.is_found_by(|| say_so(&renderer), now));

        // Those that were decoded before it fail for a while, and there is
        // nothing more to find.
        let nothing = || panic!("the window would flash black");
        assert!(!reset.is_found_by(nothing, now));
        say_so(&renderer);
        assert!(reset.is_found_by(|| panic!("it was said"), now));
    }

    #[test]
    fn a_reset_is_heard_of_once_and_leaves_what_the_user_did() {
        let renderer = InMemory::with_window(Size::new(64, 36));
        let events = renderer.reset.events.clone();
        let mut reset = Reset::new(events.clone());
        let now = Instant::now();
        assert!(!reset.has_come(now));
        assert!(!reset.excuses(now));

        events.push_event(Event::Quit { timestamp: 0 }).unwrap();
        say_so(&renderer);

        assert!(reset.has_come(now));
        assert!(!reset.has_come(now));
        assert!(reset.excuses(now + PATIENCE / 2));
        assert!(!reset.excuses(now + PATIENCE));
        let left: Vec<Event> = events.peek_events(16);
        assert!(left.iter().any(|event| matches!(event, Event::Quit { .. })));
    }
}
