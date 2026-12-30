//! `cast-host displays`: says which displays this machine could show, or has
//! its desktop ask its user anew.

use std::time::Duration;

use cast_capture::backend::{self, Wanted};
use cast_core::console;
use cast_core::displays::{Display, Displays};
use cast_local::asked;
use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::Source;

/// What the user writes after the name of the program.
pub(crate) const NAME: &str = "displays";

/// The option of another program that shows them to the user.
const JSON: &str = "json";

/// The option of a user who wants the desktop to ask them.
const CHOOSE: &str = "choose";

/// How long a screen that was chosen may take to show something. A desktop
/// sends a picture as soon as it is asked for one.
const PATIENCE: Duration = Duration::from_secs(5);

/// `program`, which can also be asked for this instead of a stream.
pub(crate) fn beside(program: Command) -> Command {
    let displays = Command::new(NAME)
        .about(
            "Say which displays this machine has, each by the name that `--display` takes. Nothing \
             is streamed",
        )
        .arg(
            Arg::new(JSON)
                .long(JSON)
                .action(ArgAction::SetTrue)
                .help("Write them to the output too, for another program to read"),
        )
        .arg(
            Arg::new(CHOOSE)
                .long(CHOOSE)
                .action(ArgAction::SetTrue)
                .conflicts_with(JSON)
                .help(
                    "On Linux, have the desktop ask which screen others see from now on, and end. \
                     A host that runs shows it from the next client on",
                ),
        );
    program.subcommand(displays)
}

/// Does what the `options` say with the displays of this machine.
pub(crate) fn report(options: &ArgMatches) -> anyhow::Result<()> {
    let displays = backend::displays();
    if options.get_flag(CHOOSE) {
        return choose(&displays);
    }
    match &displays {
        Displays::AskedByTheDesktop => console::say(
            "The desktop asks which screen to share, and `cast-host displays --choose` has it ask \
             again.",
        ),
        Displays::OneOf(displays) if displays.is_empty() => {
            console::say("This machine has no display.");
        }
        Displays::OneOf(displays) => displays.iter().for_each(|one| console::say(line(one))),
    }
    if options.get_flag(JSON) {
        asked::hand_over(&displays)?;
    }
    Ok(())
}

/// Has the user choose with the desktop, which remembers it for the hosts to
/// come and for the next stream of one that runs.
fn choose(displays: &Displays) -> anyhow::Result<()> {
    if let Displays::OneOf(_) = displays {
        anyhow::bail!("this system asks nobody; `--display` tells a host which one to show");
    }
    let wanted = Wanted {
        display: None,
        memory: Source::memory()?,
        asks_anew: true,
    };
    // It is captured until it shows something. What it did before is not
    // forgotten for less.
    let mut capturer = Source::Screen(wanted).open(None)?;
    cast_capture::wait_for_a_picture(&mut *capturer, PATIENCE)?;
    tracing::info!("the screen that was chosen is shown from the next client on");
    Ok(())
}

/// How `display` is told to the user of a console.
fn line(display: &Display) -> String {
    let Display {
        id,
        is_main,
        x,
        y,
        width,
        height,
    } = display;
    let main = if *is_main { ", the main one" } else { "" };
    format!("{id}: {width}x{height} at {x},{y}{main}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_is_listed_by_the_name_that_the_command_line_takes() {
        let mut display = Display {
            id: "ABC1234#5&1a2b3c4d&0&UID4353".to_owned(),
            is_main: true,
            x: 0,
            y: 0,
            width: 2_560,
            height: 1_440,
        };
        let main = "ABC1234#5&1a2b3c4d&0&UID4353: 2560x1440 at 0,0, the main one";
        assert_eq!(line(&display), main);

        display.is_main = false;
        display.x = -2_560;
        let other = "ABC1234#5&1a2b3c4d&0&UID4353: 2560x1440 at -2560,0";
        assert_eq!(line(&display), other);
    }
}
