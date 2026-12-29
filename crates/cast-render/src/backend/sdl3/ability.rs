//! Whether this machine shows a stream, found out with a window that nobody
//! sees.

use cast_core::ability::{Ability, Way};
use cast_frame::GpuDevice;

use super::{INITIAL_SIZE, Opening, Pacing, Sdl3Renderer, Seen};

/// Whether this machine can show a stream in a window, and the graphics card
/// that a window here shares with a decoder, if it shares one.
///
/// Must be called on the first thread of the program, as
/// [`Sdl3Renderer::open`].
#[must_use]
pub fn ability() -> (Ability, Option<GpuDevice>) {
    // A window that is not seen has no refresh to wait for.
    let opening = Opening {
        pacing: Pacing::Immediate,
        full_screen: false,
        report: false,
        way_out: "",
    };
    let window = Sdl3Renderer::open_as(Seen::No, "", INITIAL_SIZE, opening);
    let device = window.as_ref().ok().and_then(Sdl3Renderer::gpu_device);
    let how = window.as_ref().map_or_else(
        |_| String::new(),
        |window| {
            let shares = if device.is_some() {
                "shares its"
            } else {
                "shares no"
            };
            let interface = &window.canvas.renderer_name;
            format!("it draws with {interface}, and {shares} graphics card with a decoder")
        },
    );
    let ability = Ability {
        what: "show the stream in a window".to_owned(),
        ways: vec![Way::tried("SDL3", &how, window)],
    };
    (ability, device)
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use super::super::tests::SDL;
    use super::*;

    #[test]
    fn a_window_says_what_it_draws_with_and_where_there_can_be_none_why() {
        let _alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
        let tried_with = |driver| {
            sdl3::hint::set("SDL_VIDEO_DRIVER", driver);
            sdl3::hint::set("SDL_RENDER_DRIVER", "software");
            let (ability, device) = ability();
            assert!(device.is_none());
            ability.ways[0].outcome.clone()
        };

        assert_eq!(
            tried_with("dummy").unwrap(),
            "it draws with software, and shares no graphics card with a decoder"
        );
        assert!(tried_with("no such driver").is_err());
    }
}
