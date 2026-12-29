//! NiquinCast: the window from which its user sees the computers they know,
//! and lets others see this one.
//!
//! It shows no stream and captures nothing. It starts `cast-client` and
//! `cast-host` for that, which lie beside it, and goes on when one of them
//! crashes; a host goes on when this window is closed. See ADR 0069.

// Without a console behind the window. It means nothing on other systems.
#![windows_subsystem = "windows"]

mod interface;
mod look;
mod machine;
mod model;
mod screens;
mod settings;
#[cfg(test)]
mod testing;
mod theme;
mod words;

use std::process::ExitCode;

use anyhow::Context;
use cast_core::{app, paths};
use cast_local::desk::OnlyWindow;
use cast_local::{Program, login};
use cast_words::Language;
use clap::Parser;
use eframe::NativeOptions;
use eframe::egui::ViewportBuilder;
use eframe::icon_data;

use crate::interface::Interface;
use crate::machine::{HOST, Machine, ThisMachine};

/// What the title bar says, and how the desktop knows the window.
const TITLE: &str = "NiquinCast";
const APP_ID: &str = "niquincast";
/// For the desktops that take it from the window. The others find the one that
/// was installed by the name above.
const ICON: &[u8] = include_bytes!("../../../packaging/icon/niquincast.png");

const SIZE: [f32; 2] = [840.0, 620.0];
const LEAST_SIZE: [f32; 2] = [560.0, 420.0];

/// The window of NiquinCast. Without any option, that is all it does.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Let others come in to this computer by the settings that were made in
    /// the window, and show none: for what starts programs when a user logs in.
    #[arg(long)]
    allow_access: bool,

    /// Have this computer no longer do that when its user logs in: for what
    /// takes this program away.
    #[arg(long, conflicts_with = "allow_access")]
    not_at_login: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(APP_ID, || {
        if cli.allow_access {
            allow_access()
        } else if cli.not_at_login {
            login::set(false).context("it may still start at login")?;
            Ok(())
        } else {
            open_the_window()
        }
    })
}

/// Has a host take the place of this program.
fn allow_access() -> anyhow::Result<()> {
    // Not by those of a first start if they cannot be read: the user may have
    // chosen that others do not reach this computer from the network.
    let settings = ThisMachine::of_this_user()?.settings();
    let settings = settings.map_err(|_| anyhow::anyhow!("the settings cannot be read"))?;
    tracing::info!("a host starts without the window");
    Program::hand_over(HOST, &settings.host_order().arguments()).context("no host was started")
}

fn open_the_window() -> anyhow::Result<()> {
    let only = match OnlyWindow::in_directory(&paths::desk_dir()?) {
        Ok(Some(only)) => Some(only),
        Ok(None) => {
            tracing::info!("there is a window already, which was called to the front");
            return Ok(());
        }
        // It can still say what is wrong with the files.
        Err(error) => {
            let error = app::chain(&error);
            tracing::warn!(error, "there may be another window");
            None
        }
    };
    let machine = Box::new(ThisMachine::of_this_user()?);
    let logs = paths::log_dir()?.display().to_string();
    let language = Language::of_the_system();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        ?language,
        "the interface starts"
    );
    let options = NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_icon(icon_data::from_png_bytes(ICON).context("the icon cannot be read")?)
            .with_inner_size(SIZE)
            .with_min_inner_size(LEAST_SIZE),
        ..NativeOptions::default()
    };
    let make = |cc: &eframe::CreationContext<'_>| {
        let themes = theme::follow(&cc.egui_ctx);
        let words = words::of(language);
        let interface = Interface::of(machine, only, words, logs, themes, &cc.egui_ctx);
        Ok(Box::new(interface) as Box<dyn eframe::App>)
    };
    // Its error may stay on its thread alone, which one for the log may not.
    eframe::run_native(TITLE, options, Box::new(make))
        .map_err(|error| anyhow::anyhow!("{error}"))
        .context("the window could not be opened")
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn what_the_system_starts_at_login_is_a_host_without_a_window() {
        let unit = include_str!("../../../packaging/linux/app-niquincast.service");
        let mut lines = unit.lines();
        let command = lines.find_map(|line| line.strip_prefix("ExecStart=/usr/bin/"));
        // And as the list of Windows has it.
        let listed = format!("niquincast {}", login::ALLOW_ACCESS);

        Cli::command().debug_assert();
        for command in [command.unwrap(), &listed] {
            let cli = Cli::try_parse_from(command.split(' ')).unwrap();
            assert!(cli.allow_access && command.starts_with(APP_ID));
        }
        assert!(!Cli::try_parse_from([APP_ID]).unwrap().allow_access);
    }

    #[test]
    fn the_entry_of_the_menu_is_that_of_the_window() {
        let entry = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/linux");
        let entry = std::fs::read_to_string(format!("{entry}/{APP_ID}.desktop")).unwrap();

        for line in ["Exec=niquincast", "Icon=niquincast"] {
            assert!(entry.lines().any(|other| other == line), "no `{line}`");
        }
        // How a desktop of X11 knows it.
        assert!(entry.contains(&format!("\nStartupWMClass={APP_ID}\n")));
    }

    #[test]
    fn the_window_has_its_icon() {
        let icon = icon_data::from_png_bytes(ICON).unwrap();

        assert_eq!((icon.width, icon.height), (256, 256));
    }
}
