//! Whether the desktop of the user is light or dark.

use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use dark_light::Mode;
use eframe::egui::{Context, Theme};

/// How long the first window waits to be told. The desktop answers in some
/// milliseconds, or not at all.
const PATIENCE: Duration = Duration::from_millis(300);

/// Follows the desktop from now on. Gives `ctx` its theme of now, and returns
/// where each change is told from then on.
pub(crate) fn follow(ctx: &Context) -> Receiver<Theme> {
    let (sender, receiver) = mpsc::channel();
    let following = thread::Builder::new().name("cast-theme".to_owned()).spawn({
        let ctx = ctx.clone();
        move || {
            // The changes first, so that none falls between the two.
            let changes = dark_light::subscribe();
            let now = dark_light::detect().unwrap_or_else(|error| {
                tracing::debug!(%error, "the desktop does not say whether it is dark");
                Mode::Unspecified
            });
            let changes = changes.iter().flat_map(|changes| changes.iter());
            for mode in std::iter::once(now).chain(changes) {
                if sender.send(theme_of(mode)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    if let Err(error) = following {
        tracing::warn!(%error, "the interface does not follow the desktop");
    }
    ctx.set_theme(receiver.recv_timeout(PATIENCE).unwrap_or(Theme::Light));
    receiver
}

/// A desktop that has no opinion is a light one.
fn theme_of(mode: Mode) -> Theme {
    match mode {
        Mode::Dark => Theme::Dark,
        Mode::Light | Mode::Unspecified => Theme::Light,
    }
}
