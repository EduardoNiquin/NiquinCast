//! The icon itself, as `org.kde.StatusNotifierItem`: the desktop asks for its
//! picture and what it says, and draws it itself.

#![allow(
    clippy::used_underscore_binding,
    reason = "what D-Bus hands over is named, though not all of it is wanted"
)]

use zbus::{ObjectPath, interface, object_server::SignalEmitter};

use super::{Shared, menu};
use crate::picture;

/// Where the icon is found.
pub(super) const PATH: &str = "/StatusNotifierItem";

/// The sizes it is drawn in, for the panels there are. A desktop takes the
/// next larger one and makes it smaller.
const SIZES: [u16; 6] = [16, 22, 24, 32, 48, 64];

/// A picture: its width, its height, and four bytes for each pixel, how opaque
/// it is and then its red, green and blue.
type Pixmap = (i32, i32, Vec<u8>);

/// See the module.
pub(super) struct Notifier(pub(super) Shared);

impl Notifier {
    fn pictures(&self) -> Vec<Pixmap> {
        let is_watched = self.0.seen().is_watched;
        let of_size = |size: u16| {
            let mut pixels = picture::drawn(size, is_watched);
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.rotate_right(1);
            }
            (size.into(), size.into(), pixels)
        };
        SIZES.map(of_size).into()
    }
}

#[interface(name = "org.kde.StatusNotifierItem")]
#[allow(clippy::unused_self, reason = "it is how D-Bus calls them")]
impl Notifier {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "SystemServices"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        "niquincast"
    }

    #[zbus(property)]
    fn title(&self) -> &'static str {
        super::NAME
    }

    /// It is always worth a look: others may come in.
    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &'static str {
        ""
    }

    /// None: a name would be preferred to the pictures, which say more.
    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.pictures()
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (&'static str, Vec<Pixmap>, &'static str, String) {
        ("", Vec::new(), super::NAME, escaped(&self.0.seen().text))
    }

    /// To press the icon opens the window. The menu comes otherwise.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(menu::PATH)
    }

    /// What allows the window that is opened next to come to the front.
    fn provide_xdg_activation_token(&self, token: String) {
        self.0.may_come_forward_with(token);
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.0.open();
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// The desktop has the menu and shows it itself.
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Tells the desktop that the icon looks and says something else now.
pub(super) async fn has_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
    Notifier::new_icon(emitter).await?;
    Notifier::new_tool_tip(emitter).await
}

/// `text` where a desktop looks for markup. The name of a client may have
/// anything in it.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
