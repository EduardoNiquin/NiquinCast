//! The window: looks at the machine now and then, and draws what it knows.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use cast_local::desk::OnlyWindow;
use eframe::egui::{Context, Theme, Ui, UserAttentionType, ViewportCommand};

use crate::look;
use crate::machine::Machine;
use crate::model::Model;
use crate::screens::{self, Scene};
use crate::words::Words;

/// How often to look what has changed. Often enough for a button to feel
/// answered; it takes the reading of some small files.
const LOOK_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) struct Interface {
    machine: Box<dyn Machine>,
    /// By which it is the one window of its user, if that is known.
    only: Option<OnlyWindow>,
    model: Model,
    words: &'static Words,
    /// Where the logs are.
    logs: String,
    /// Says when the desktop has turned light or dark.
    themes: Receiver<Theme>,
    looked: Instant,
}

impl Interface {
    pub(crate) fn of(
        machine: Box<dyn Machine>,
        only: Option<OnlyWindow>,
        words: &'static Words,
        logs: String,
        themes: Receiver<Theme>,
        ctx: &Context,
    ) -> Self {
        look::put_on(ctx);
        Self {
            model: Model::of(machine.as_ref()),
            machine,
            only,
            words,
            logs,
            themes,
            looked: Instant::now(),
        }
    }
}

impl eframe::App for Interface {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(theme) = self.themes.try_iter().last() {
            ctx.set_theme(theme);
        }
        if self.looked.elapsed() >= LOOK_INTERVAL {
            self.looked = Instant::now();
            self.model.refresh(self.machine.as_ref());
            if self.only.as_ref().is_some_and(OnlyWindow::was_called) {
                come_forward(ctx);
            }
        }
        ctx.request_repaint_after(LOOK_INTERVAL);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let scene = Scene {
            machine: self.machine.as_ref(),
            words: self.words,
            logs: &self.logs,
        };
        screens::show(ui, &mut self.model, &scene);
    }
}

/// Brings the window to the front, or has the desktop mark it where a window
/// may not come forward by itself, as on Wayland.
fn come_forward(ctx: &Context) {
    for command in [
        ViewportCommand::Minimized(false),
        ViewportCommand::Focus,
        ViewportCommand::RequestUserAttention(UserAttentionType::Informational),
    ] {
        ctx.send_viewport_cmd(command);
    }
}
