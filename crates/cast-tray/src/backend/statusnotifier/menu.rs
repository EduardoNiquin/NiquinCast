//! The menu of the icon, as `com.canonical.dbusmenu`: the desktop asks what is
//! in it, draws it itself, and says what was pressed.

#![allow(
    clippy::used_underscore_binding,
    reason = "what D-Bus hands over is named, though not all of it is wanted"
)]

use std::collections::HashMap;

use serde::Serialize;
use zbus::{Type, Variant, interface, object_server::SignalEmitter};

use super::Shared;
use crate::Wish;

/// Where the menu is found.
pub(super) const PATH: &str = "/MenuBar";

/// What is in the menu, from above. The menu itself is 0.
const ALL: i32 = 0;
const TEXT: i32 = 1;
const LINE: i32 = 2;
const OPEN: i32 = 3;
const STOP: i32 = 4;
const ITEMS: [i32; 4] = [TEXT, LINE, OPEN, STOP];

type Properties = HashMap<&'static str, Variant<'static>>;

/// An item, and what is below it.
#[derive(Serialize, Type)]
pub(super) struct Layout {
    id: i32,
    properties: Properties,
    children: Vec<Variant<'static>>,
}

/// See the module.
pub(super) struct Menu(pub(super) Shared);

impl Menu {
    fn properties_of(&self, id: i32) -> Properties {
        let text = |text: &str| Variant::from(text.to_owned());
        match id {
            ALL => HashMap::from([("children-display", text("submenu"))]),
            // It says something, and nothing happens when it is pressed.
            TEXT => HashMap::from([
                ("label", text(&without_shortcuts(&self.0.seen().text))),
                ("enabled", Variant::from(false)),
            ]),
            LINE => HashMap::from([("type", text("separator"))]),
            OPEN => HashMap::from([("label", text(&without_shortcuts(&self.0.labels.open)))]),
            STOP => HashMap::from([("label", text(&without_shortcuts(&self.0.labels.stop)))]),
            _ => HashMap::new(),
        }
    }

    fn pressed(&self, id: i32, event: &str) {
        match (id, event) {
            (OPEN, "clicked") => self.0.open(),
            (STOP, "clicked") => self.0.wish(Wish::Stop),
            _ => {}
        }
    }
}

/// `text` as a label, in which `_` is before the letter of a shortcut.
fn without_shortcuts(text: &str) -> String {
    text.replace('_', "__")
}

#[interface(name = "com.canonical.dbusmenu")]
#[allow(
    clippy::needless_pass_by_value,
    clippy::unused_self,
    reason = "it is how D-Bus calls them"
)]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Layout) {
        let children = ITEMS.iter().filter(|_| parent == ALL).map(|&id| {
            let none: Vec<Variant<'static>> = Vec::new();
            Variant::from((id, self.properties_of(id), none))
        });
        let layout = Layout {
            id: parent,
            properties: self.properties_of(parent),
            children: children.collect(),
        };
        (self.0.revision(), layout)
    }

    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Properties)> {
        // None stands for all of them.
        let ids = if ids.is_empty() { ITEMS.to_vec() } else { ids };
        ids.into_iter()
            .map(|id| (id, self.properties_of(id)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<Variant<'static>> {
        let known = self.properties_of(id).remove(name);
        known.ok_or_else(|| zbus::fdo::Error::InvalidArgs("there is no such property".to_owned()))
    }

    fn event(&self, id: i32, event: &str, _data: Variant<'_>, _time: u32) {
        self.pressed(id, event);
    }

    fn event_group(&self, events: Vec<(i32, String, Variant<'_>, u32)>) -> Vec<i32> {
        for (id, event, ..) in &events {
            self.pressed(*id, event);
        }
        Vec::new()
    }

    /// Whether the menu has changed without a word. It never does.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    pub(super) async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// Tells the desktop that the menu says something else now.
pub(super) async fn has_changed(emitter: &SignalEmitter<'_>, revision: u32) -> zbus::Result<()> {
    Menu::layout_updated(emitter, revision, ALL).await
}
