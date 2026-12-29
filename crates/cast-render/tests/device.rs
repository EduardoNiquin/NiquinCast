//! The graphics card a window hands out, once the window is closed.
//!
//! In a program of its own: the tests inside the crate make devices of
//! their own, which links the library of the graphics card into them and
//! keeps it loaded for good. A client has it only from its window.

#![cfg(feature = "sdl3")]

use cast_render::backend::sdl3::{Opening, Pacing, Sdl3Renderer};

#[test]
fn a_device_may_be_let_go_of_after_the_window_it_came_from() {
    // A window that draws on the graphics card, in software so that every
    // machine has one, where the system has such windows. Elsewhere there
    // is no device to hand out.
    sdl3::hint::set("SDL_VIDEO_DRIVER", "windows,dummy");
    sdl3::hint::set("SDL_RENDER_DRIVER", "direct3d11,software");
    sdl3::hint::set("SDL_RENDER_DIRECT3D11_WARP", "1");
    let opening = Opening {
        pacing: Pacing::Immediate,
        full_screen: false,
        report: false,
        way_out: "",
    };
    let window = Sdl3Renderer::open("test", opening).unwrap();
    let device = window.gpu_device();
    let another = device.clone();

    drop(window);

    // Each lets go of the device through the library it is made of. If that
    // was unloaded with the window, the process ends here.
    drop(device);
    drop(another);
}
