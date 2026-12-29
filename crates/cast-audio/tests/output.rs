//! Whether SDL finds an output, on one that plays nothing and on none.
//!
//! In a program of its own, with a single test: SDL belongs to the first
//! thread that uses it.

#![cfg(feature = "sdl3")]

use cast_audio::backend::sdl3::ability;

#[test]
fn a_machine_without_a_driver_of_sound_says_that_it_plays_none() {
    // The driver of SDL that takes samples as a sound card would, and
    // drops them.
    sdl3::hint::set("SDL_AUDIO_DRIVER", "dummy");
    let with_an_output = ability();
    sdl3::hint::set("SDL_AUDIO_DRIVER", "no such driver");
    let without = ability();

    assert!(with_an_output.ways[0].outcome.is_ok(), "{with_an_output:?}");
    assert!(without.ways[0].outcome.is_err(), "{without:?}");
}
