//! What a client tells its user while there is no picture to look at.
//!
//! A client may have been started without a terminal. A window that is
//! black, or that flashes and is gone, says nothing to its user.

use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use cast_core::trouble::Trouble;
use cast_render::{RenderError, Renderer, SurfaceState};
use cast_words::Words;

use super::ATTEND_INTERVAL;
use crate::{SessionError, StopSignal};

/// How long the first picture may take before the user is told that the
/// host has not shown its screen. One that need not ask anybody shows it
/// sooner, and a notice that flashes would only startle.
const UNREMARKABLE: Duration = Duration::from_secs(1);

/// When the host greeted this client, once it has.
#[derive(Debug, Default)]
pub(super) struct Greeted(OnceLock<Instant>);

impl Greeted {
    /// Takes note that the host greeted this client at `now`.
    pub(super) fn at(&self, now: Instant) {
        // It greets once.
        let _ = self.0.set(now);
    }

    /// Whether the first picture has taken so long by `now` that the user
    /// is to be told.
    fn is_long_ago(&self, now: Instant) -> bool {
        self.0
            .get()
            .is_some_and(|&greeted| now.saturating_duration_since(greeted) >= UNREMARKABLE)
    }
}

/// Tells the user, once, that the first picture is a long time coming.
#[derive(Debug)]
pub(super) struct Waiting {
    words: &'static Words,
    is_told: bool,
}

impl Waiting {
    pub(super) fn saying(words: &'static Words) -> Self {
        Self {
            words,
            is_told: false,
        }
    }

    /// Says so on `renderer` if it is time to, given that no picture has
    /// come by `now`.
    pub(super) fn tell_if_long(
        &mut self,
        renderer: &mut dyn Renderer,
        greeted: &Greeted,
        now: Instant,
    ) -> Result<(), RenderError> {
        if !self.is_told && greeted.is_long_ago(now) {
            self.is_told = true;
            renderer.notice(self.words.stream.waiting)?;
        }
        Ok(())
    }
}

/// Shows on `renderer` why there is no stream, or no longer, if `error` is
/// something its user can do something about, and returns once they have
/// closed it or `stop` is requested. Returns at once if nobody can see it.
///
/// The connection is to be gone by then: a host waits for a client it
/// refused to hang up.
pub(super) fn show_until_closed(
    renderer: &mut dyn Renderer,
    error: &SessionError,
    words: &Words,
    stop: &StopSignal,
) -> Result<(), RenderError> {
    if !is_for_the_user(error) {
        return Ok(());
    }
    explain(renderer, error.into(), words, stop)
}

/// Shows on `renderer`, in `words` of its user, the `trouble` for which there
/// is no stream, or no longer, and returns once they have closed it or `stop`
/// is requested. Returns at once if nobody can see it.
///
/// It is for what the user can do something about, also before there is a
/// connection to a host.
///
/// # Errors
///
/// Returns a [`RenderError`] when the renderer cannot show it.
pub fn explain(
    renderer: &mut dyn Renderer,
    trouble: Trouble,
    words: &Words,
    stop: &StopSignal,
) -> Result<(), RenderError> {
    // There is nothing left to control, and the user needs their pointer
    // and their keys to close the window.
    renderer.controls_host(false);
    if !renderer.notice((words.trouble)(trouble))? {
        return Ok(());
    }
    tracing::info!(
        %trouble,
        "the window says why there is no stream, until it is closed"
    );
    while !stop.is_requested() && renderer.attend()? == SurfaceState::Open {
        thread::sleep(ATTEND_INTERVAL);
    }
    Ok(())
}

/// Whether `error` says something its user can act upon.
const fn is_for_the_user(error: &SessionError) -> bool {
    matches!(
        error,
        SessionError::Refused(_)
            | SessionError::IncompatibleVersion { .. }
            | SessionError::NoCommonCodec { .. }
    )
}
