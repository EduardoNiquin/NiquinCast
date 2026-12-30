//! Scripted peers, a played desktop and played gamepads for the unit tests of this crate,
//! which may not name a backend.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_capture::{CaptureError, Captured, Capturer, Region};
use cast_frame::{Pad, PadSlot, Rumble, Size};
use cast_input::{Action, Gamepads, Injector, InputError, OnRumble};
use cast_transport::{
    Connection, Delivery, HangUp, MessageReceiver, MessageSender, PromptSender, Received, Route,
    TransportError,
};

/// Longer than anything a test waits for: one that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(10);

/// More receives than any test makes. A caller that asks without ever
/// pausing gets here in no time, long before it could exhaust the memory
/// its waits are recorded in.
const MAX_RECEIVES: usize = 1_000;

/// A peer that says what its script holds and then stays silent, without
/// ever leaving.
///
/// It loses its own patience with a caller that never stops waiting for it,
/// or that asks again and again without waiting at all, so that such a
/// caller fails its test instead of hanging it.
pub(crate) struct ScriptedPeer {
    script: VecDeque<Received>,
    /// For how long it has been waited for in silence.
    silence: Duration,
    /// The time each receive was allowed to take, in the order they were
    /// made.
    pub(crate) waits: Arc<Mutex<Vec<Duration>>>,
}

impl ScriptedPeer {
    pub(crate) fn saying(script: impl IntoIterator<Item = Received>) -> Self {
        Self {
            script: script.into_iter().collect(),
            silence: Duration::ZERO,
            waits: Arc::default(),
        }
    }

    pub(crate) fn silent() -> Self {
        Self::saying([])
    }

    /// A connection to this peer, which takes whatever is sent to it.
    pub(crate) fn connection(self) -> Connection {
        Connection {
            sender: Box::new(Sink),
            receiver: Box::new(self),
            route: Route::default(),
        }
    }
}

impl MessageReceiver for ScriptedPeer {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        let receives = {
            let mut waits = self.waits.lock().unwrap();
            waits.push(timeout);
            waits.len()
        };
        assert!(
            receives <= MAX_RECEIVES,
            "asked {receives} times: the wait for this peer never ends"
        );
        if let Some(next) = self.script.pop_front() {
            return Ok(next);
        }
        self.silence = self.silence.saturating_add(timeout);
        assert!(
            self.silence < PATIENCE,
            "the wait for a silent peer never ended"
        );
        std::thread::sleep(timeout);
        Ok(Received::TimedOut)
    }
}

/// Takes every message and delivers none.
struct Sink;

impl MessageSender for Sink {
    fn send(&mut self, _delivery: Delivery, _message: Vec<u8>) -> Result<(), TransportError> {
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

/// A desktop of one display, of 2,560 by 1,440, as its source of frames and
/// as what takes its input. It shows nothing and has every button and key.
/// A clone is the same desktop.
#[derive(Clone, Default)]
pub(crate) struct PlayedDesktop {
    done: Arc<Mutex<Vec<Action>>>,
}

impl PlayedDesktop {
    /// What was done on it, in order.
    pub(crate) fn done(&self) -> Vec<Action> {
        self.done.lock().unwrap().clone()
    }
}

impl Capturer for PlayedDesktop {
    fn epoch(&self) -> Instant {
        Instant::now()
    }

    fn region(&self) -> Option<Region> {
        Some(Region {
            x: 0,
            y: 0,
            size: Size::new(2_560, 1_440),
        })
    }

    fn next_frame(&mut self, _timeout: Duration) -> Result<Captured, CaptureError> {
        Ok(Captured::Ended)
    }
}

impl Injector for PlayedDesktop {
    fn inject(&mut self, action: Action) -> Result<bool, InputError> {
        let mut done = self.done.lock().unwrap();
        assert!(done.len() < MAX_RECEIVES, "the test never ends");
        done.push(action);
        Ok(true)
    }
}

/// Gamepads that no game sees. They break once they were held as often as
/// their test lets them. A clone is the same gamepads.
#[derive(Clone)]
pub(crate) struct PlayedPads(Arc<Mutex<PadsPlayed>>);

struct PadsPlayed {
    told: Vec<(PadSlot, Option<Pad>)>,
    holds_left: usize,
    on_rumble: Option<OnRumble>,
}

impl Default for PlayedPads {
    fn default() -> Self {
        Self::that_break_after(MAX_RECEIVES)
    }
}

impl PlayedPads {
    pub(crate) fn that_break_after(holds: usize) -> Self {
        Self(Arc::new(Mutex::new(PadsPlayed {
            told: Vec::new(),
            holds_left: holds,
            on_rumble: None,
        })))
    }

    /// How each was held, or that it was unplugged, in order.
    pub(crate) fn told(&self) -> Vec<(PadSlot, Option<Pad>)> {
        self.0.lock().unwrap().told.clone()
    }

    /// Has the one at `slot` rumble, as a game would.
    pub(crate) fn rumble(&self, slot: PadSlot, rumble: Rumble) {
        let on_rumble = self.0.lock().unwrap().on_rumble.clone();
        on_rumble.expect("somebody listens")(slot, rumble);
    }
}

impl Gamepads for PlayedPads {
    fn hold(&mut self, slot: PadSlot, pad: Pad) -> Result<(), InputError> {
        let mut played = self.0.lock().unwrap();
        played.holds_left = played
            .holds_left
            .checked_sub(1)
            .ok_or(InputError::NoGamepads)?;
        played.told.push((slot, Some(pad)));
        Ok(())
    }

    fn unplug(&mut self, slot: PadSlot) {
        self.0.lock().unwrap().told.push((slot, None));
    }

    fn on_rumble(&mut self, told: OnRumble) {
        self.0.lock().unwrap().on_rumble = Some(told);
    }
}
