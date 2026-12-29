//! The systemd of a user, which starts what its units say once the desktop is
//! there. The unit comes with the RPM.
//!
//! It is spoken to through `systemctl`, whose words for how a unit stands are
//! documented and the same in every language.

use std::io::{self, ErrorKind};
use std::process::{Command, ExitStatus};
use std::time::Duration;

use crate::login::{AtLogin, Obstacle};
use crate::program;

/// The unit that starts a host.
const UNIT: &str = "app-niquincast.service";
/// What a desktop reaches when it is there, with which the unit starts.
const DESKTOP: &str = "graphical-session.target";

/// How long `systemctl` may take. It waits for nothing that it is asked here.
const PATIENCE: Duration = Duration::from_secs(10);

pub(crate) fn state() -> io::Result<AtLogin> {
    read(|verb, unit| systemctl(verb, unit).map(|(_, word)| word))
}

pub(crate) fn set(is_to_start: bool) -> io::Result<()> {
    let verb = if is_to_start { "enable" } else { "disable" };
    let (status, _) = systemctl(verb, UNIT)?;
    if !status.success() {
        // How the unit stands then says more than this does.
        tracing::warn!(verb, unit = UNIT, %status, "systemd did not do as it was told");
    }
    Ok(())
}

/// How `systemctl` ends when it is asked for `verb` of `unit`, which it does
/// with an error too when the answer is a no, and the first word that it
/// answers. There is none when it reaches no systemd.
fn systemctl(verb: &str, unit: &str) -> io::Result<(ExitStatus, String)> {
    let mut command = Command::new("systemctl");
    command.args(["--user", "--no-ask-password", verb, unit]);
    let (status, answer) = program::finished(&mut command, PATIENCE)?;
    let answer = String::from_utf8_lossy(&answer);
    let word = answer.split_whitespace().next().unwrap_or_default();
    tracing::debug!(verb, unit, word, %status, "systemd was asked");
    Ok((status, word.to_owned()))
}

/// How the unit stands, by what `ask` answers for a verb and a unit.
fn read(ask: impl Fn(&str, &str) -> io::Result<String>) -> io::Result<AtLogin> {
    let off_for = |obstacle| {
        Ok(AtLogin {
            is_on: false,
            obstacle: Some(obstacle),
        })
    };
    let desktop = match ask("is-active", DESKTOP) {
        Ok(desktop) => desktop,
        // Another system than systemd.
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    if desktop.is_empty() {
        return off_for(Obstacle::NoSystemd);
    }
    let is_on = match ask("is-enabled", UNIT)?.as_str() {
        "enabled" | "enabled-runtime" => true,
        "disabled" => false,
        "masked" | "masked-runtime" => return off_for(Obstacle::Forbidden),
        _ => return off_for(Obstacle::NotInstalled),
    };
    Ok(AtLogin {
        is_on,
        obstacle: (desktop != "active").then_some(Obstacle::SilentDesktop),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How it stands where systemd says this of the desktop and of the unit.
    fn said(desktop: &str, unit: &str) -> AtLogin {
        read(|verb, of| {
            Ok(match (verb, of) {
                ("is-active", DESKTOP) => desktop.to_owned(),
                ("is-enabled", UNIT) => unit.to_owned(),
                other => panic!("asked for {other:?}"),
            })
        })
        .unwrap()
    }

    #[test]
    fn it_is_on_if_systemd_says_so() {
        for (unit, is_on) in [
            ("enabled", true),
            ("enabled-runtime", true),
            ("disabled", false),
        ] {
            let obstacle = None;
            assert_eq!(said("active", unit), AtLogin { is_on, obstacle });
        }
    }

    #[test]
    fn what_is_in_the_way_is_told_apart() {
        for (desktop, unit, obstacle) in [
            ("", "", Obstacle::NoSystemd),
            ("active", "not-found", Obstacle::NotInstalled),
            // As an earlier systemd says it.
            ("active", "", Obstacle::NotInstalled),
            ("active", "masked", Obstacle::Forbidden),
            ("active", "masked-runtime", Obstacle::Forbidden),
            ("inactive", "disabled", Obstacle::SilentDesktop),
        ] {
            let expected = AtLogin {
                is_on: false,
                obstacle: Some(obstacle),
            };
            assert_eq!(said(desktop, unit), expected, "{desktop:?}, {unit:?}");
        }
        // It can still be turned off there.
        assert!(said("inactive", "enabled").is_on);
    }

    #[test]
    fn a_system_without_systemd_is_no_error() {
        let state = read(|_, _| Err(ErrorKind::NotFound.into())).unwrap();

        assert_eq!(state.obstacle, Some(Obstacle::NoSystemd));
        assert!(read(|_, _| Err(ErrorKind::TimedOut.into())).is_err());
    }

    #[test]
    fn the_unit_is_the_one_that_is_installed() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/linux");
        let unit = std::fs::read_to_string(format!("{root}/{UNIT}")).unwrap();

        assert!(unit.contains(&format!("\nWantedBy={DESKTOP}\n")));
        let spec = std::fs::read_to_string(format!("{root}/niquincast.spec")).unwrap();
        assert!(spec.contains(&format!("%{{_userunitdir}}/{UNIT}\n")));
    }
}
