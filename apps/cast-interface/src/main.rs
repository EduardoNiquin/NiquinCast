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
use cast_words::Language;
use eframe::NativeOptions;
use eframe::egui::ViewportBuilder;
use eframe::icon_data;

use crate::interface::Interface;
use crate::machine::ThisMachine;

/// What the title bar says, and how the desktop knows the window.
const TITLE: &str = "NiquinCast";
const APP_ID: &str = "niquincast";
/// For the desktops that take it from the window. The others find the one that
/// was installed by the name above.
const ICON: &[u8] = include_bytes!("../../../packaging/icon/niquincast.png");

const SIZE: [f32; 2] = [840.0, 620.0];
const LEAST_SIZE: [f32; 2] = [560.0, 420.0];

fn main() -> ExitCode {
    app::run(APP_ID, run)
}

fn run() -> anyhow::Result<()> {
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
    use super::*;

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
