//! A window that a test looks at and closes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cast_frame::Frame;
use cast_render::{RenderError, Renderer, SurfaceState};

/// More than happens to any window: a pipeline that goes on past it was not
/// stopped.
const MOST_EVENTS: usize = 50_000;

/// What happened to a window, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Presented,
    Controls(bool),
    Notice(String),
    Gone,
}

/// A window that a test looks at and closes.
#[derive(Clone, Default)]
pub(crate) struct Watched {
    events: Arc<Mutex<Vec<Event>>>,
    pub(crate) closed: Arc<AtomicBool>,
}

impl Watched {
    pub(crate) fn window(&self) -> Window {
        Window(self.clone())
    }

    pub(crate) fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn notices(&self) -> Vec<String> {
        let events = self.events().into_iter();
        events
            .filter_map(|event| match event {
                Event::Notice(notice) => Some(notice),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn is_gone(&self) -> bool {
        self.events().contains(&Event::Gone)
    }

    fn happened(&self, event: Event) {
        let mut events = self.events.lock().unwrap();
        assert!(events.len() < MOST_EVENTS, "the test never ends");
        events.push(event);
    }
}

pub(crate) struct Window(Watched);

impl Renderer for Window {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        self.0.happened(Event::Presented);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(if self.0.closed.load(Ordering::Relaxed) {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn notice(&mut self, notice: &str) -> Result<bool, RenderError> {
        self.0.happened(Event::Notice(notice.to_owned()));
        Ok(true)
    }

    fn controls_host(&mut self, controls: bool) {
        self.0.happened(Event::Controls(controls));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.0.happened(Event::Gone);
    }
}
