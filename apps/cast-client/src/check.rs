//! `cast-client check`: says what this machine can do as a client, and why
//! it cannot do the rest.

use cast_core::ability::Ability;
use clap::Command;

/// What the user writes after the name of the program.
pub(crate) const NAME: &str = "check";

/// `program`, which can also be asked for this instead of a stream.
pub(crate) fn beside(program: Command) -> Command {
    let check = Command::new(NAME).about(
        "Say what this machine can do as a client, by which means, and why others do not work. \
         No window is seen, nothing is heard and no host is needed",
    );
    program
        .subcommand(check)
        .args_conflicts_with_subcommands(true)
        .subcommand_negates_reqs(true)
}

/// Tries what a client needs, and writes to the log what came of it.
pub(crate) fn report() {
    let (window, device) = cast_render::backend::sdl3::ability();
    let mut abilities = vec![window];
    // On the card of the window, as when a stream is shown.
    abilities.extend(cast_codec::backend::decoding_abilities(device.as_ref()));
    abilities.push(cast_audio::backend::sdl3::ability());

    // Together, after what each backend had to say while it was tried.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "what this machine can do as a client"
    );
    abilities.iter().for_each(Ability::log);
}
