//! What the user of a client does and what they see it on, on its way to the
//! host, and what they are to feel of it in their hands.
//!
//! The thread that presents learns what the user does, and must not wait
//! for the connection; the one that receives may be decoding. So a third
//! one sends, in the order it was done.

use std::num::NonZeroU16;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use cast_frame::Input;
use cast_proto::Message;

use super::unsaid::Unsaid;
use super::voice::Voice;
use crate::rumbles::Rumbles;

/// What the user does and how often their display refreshes, until the host is
/// told.
#[derive(Default)]
pub(super) struct Steering {
    state: Mutex<State>,
    /// Told when there is something to tell and when there will be nothing
    /// more.
    changed: Condvar,
    /// What the host has said of how the gamepads are to rumble.
    pub(super) rumbles: Rumbles,
}

#[derive(Default)]
struct State {
    /// Whether the host lets this client control it.
    allowed: bool,
    unsaid: Unsaid,
    display: Display,
    finished: bool,
}

/// How often the display that the user looks at refreshes a second, if that is
/// known. A host that was told nothing takes it to be unknown.
#[derive(Default)]
struct Display {
    refreshes: Option<NonZeroU16>,
    told: Option<NonZeroU16>,
}

impl State {
    /// What the host is to be told next, if anything.
    fn next(&mut self) -> Option<Message> {
        let Display { refreshes, told } = &mut self.display;
        if refreshes != told {
            *told = *refreshes;
            return Some(Message::DisplayRate {
                refreshes: *refreshes,
            });
        }
        self.unsaid.next().map(Message::Input)
    }

    fn is_all_said(&self) -> bool {
        self.unsaid.is_empty() && self.display.refreshes == self.display.told
    }
}

impl Steering {
    /// Takes note of whether the host lets this client control it. What
    /// waits for a host that no longer does is not for it any more: by then
    /// it has let go of everything by itself.
    pub(super) fn allow(&self, allowed: bool) {
        let mut state = self.state();
        state.allowed = allowed;
        state.unsaid.clear();
    }

    /// Whether the host lets this client control it now.
    pub(super) fn is_allowed(&self) -> bool {
        self.state().allowed
    }

    /// Takes note that the user did `input`, if that concerns the host.
    pub(super) fn did(&self, input: Input) {
        let mut state = self.state();
        if state.allowed {
            state.unsaid.add(input);
            drop(state);
            self.changed.notify_one();
        }
    }

    /// Takes note that the display the user looks at `refreshes` so many times
    /// a second, if that is known.
    pub(super) fn sees(&self, refreshes: Option<NonZeroU16>) {
        let mut state = self.state();
        if state.display.refreshes != refreshes {
            state.display.refreshes = refreshes;
            drop(state);
            self.changed.notify_one();
        }
    }

    /// Tells the host through `voice` what the user does and how often their
    /// display refreshes, until this is finished and all was told, or the
    /// connection has ended.
    pub(super) fn tell(&self, voice: &Voice) {
        while let Some(message) = self.next() {
            // The thread that receives learns how the connection ended, and
            // says so.
            if voice.say(&message).is_err() {
                return;
            }
        }
    }

    /// Says that nothing more is to be told.
    pub(super) fn finish(&self) {
        self.state().finished = true;
        self.changed.notify_one();
    }

    /// Waits for what the host is to be told next, or none once there will
    /// be nothing more.
    fn next(&self) -> Option<Message> {
        self.changed
            .wait_while(self.state(), |state| state.is_all_said() && !state.finished)
            .unwrap_or_else(PoisonError::into_inner)
            .next()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use cast_frame::{Button, Place, Switch};
    use cast_transport::{Delivery, HangUp, MessageSender, PromptSender, TransportError};

    use super::*;

    /// A connection that takes a message each time its test lets it.
    struct Narrow {
        lets: mpsc::Receiver<()>,
        /// Told when a message waits to be taken.
        waits: mpsc::Sender<()>,
        took: Arc<Mutex<Vec<Message>>>,
    }

    impl MessageSender for Narrow {
        fn send(&mut self, _: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
            let _ = self.waits.send(());
            let let_through = self.lets.recv_timeout(Duration::from_secs(10));
            let_through.map_err(|_| TransportError::Closed)?;
            let message = Message::decode(message).unwrap();
            self.took.lock().unwrap().push(message);
            Ok(())
        }

        fn is_congested(&mut self) -> bool {
            false
        }

        fn capacity(&self) -> Option<u64> {
            None
        }

        fn was_interrupted(&mut self) -> bool {
            false
        }

        fn prompt(&self) -> Box<dyn PromptSender> {
            unimplemented!("there is no sound here")
        }

        fn hang_up(&self) -> Box<dyn HangUp> {
            unimplemented!("nobody hangs up here")
        }

        fn close(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    /// What a host is told over a connection that takes nothing while the
    /// user does what `meanwhile` holds, after what they did `first`.
    fn told(first: Input, meanwhile: impl IntoIterator<Item = Input>) -> Vec<Message> {
        let (let_through, lets) = mpsc::channel();
        let (waits, waiting) = mpsc::channel();
        let took = Arc::default();
        let voice = Voice::new(Box::new(Narrow {
            lets,
            waits,
            took: Arc::clone(&took),
        }));
        let steering = Steering::default();
        steering.allow(true);

        thread::scope(|threads| {
            threads.spawn(|| steering.tell(&voice));
            steering.did(first);
            // The first is on its way, and the others come meanwhile.
            let on_its_way = waiting.recv_timeout(Duration::from_secs(10));
            for input in meanwhile {
                steering.did(input);
            }
            for _ in 0..10 {
                let _ = let_through.send(());
            }
            steering.finish();
            drop(let_through);
            on_its_way.unwrap();
        });
        std::mem::take(&mut took.lock().unwrap())
    }

    fn at(x: u16) -> Input {
        Input::Pointer(Place { x, y: 0 })
    }

    #[test]
    fn a_slow_connection_is_told_the_newest_place_and_not_the_way_there() {
        let told = told(at(0), (1..100).map(at));

        assert_eq!(told, [at(0), at(99)].map(Message::Input));
    }

    #[test]
    fn a_slow_connection_is_told_of_every_click_where_it_was() {
        let button = Switch::Button(Button::Left);
        let click = |x| [at(x - 1), at(x), Input::Down(button), Input::Up(button)];

        let told = told(at(0), [click(10), click(20)].concat());

        let expected = [
            at(0),
            at(10),
            Input::Down(button),
            Input::Up(button),
            at(20),
            Input::Down(button),
            Input::Up(button),
        ];
        assert_eq!(told, expected.map(Message::Input));
    }

    #[test]
    fn what_waits_for_a_host_that_ends_the_control_is_not_told() {
        let steering = Steering::default();

        steering.did(at(1));
        steering.allow(true);
        steering.did(at(2));
        steering.allow(false);
        steering.did(at(3));
        steering.finish();

        assert_eq!(steering.next(), None);
    }

    #[test]
    fn a_host_is_told_how_often_the_display_refreshes_only_when_that_changes() {
        let steering = Steering::default();
        let told = |refreshes| Some(Message::DisplayRate { refreshes });
        let (slow, fast) = (NonZeroU16::new(60), NonZeroU16::new(144));
        // So that nothing to tell is told, and not waited for.
        steering.finish();

        // A host that lets nobody control it is told as well.
        steering.sees(slow);
        assert_eq!(steering.next(), told(slow));
        steering.sees(slow);
        steering.sees(fast);
        assert_eq!(steering.next(), told(fast));
        steering.sees(None);
        assert_eq!(steering.next(), told(None));

        // Back before it was told: there is nothing to say.
        steering.sees(slow);
        steering.sees(None);
        assert_eq!(steering.next(), None);
    }
}
