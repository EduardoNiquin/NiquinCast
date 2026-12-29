//! The icon and its menu as a desktop sees them, over a connection between
//! the two without a bus.

use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};

use zbus::OwnedVariant;

use super::*;

/// What a desktop reads of an item of a menu: its number, its properties and
/// what is below it.
type Read = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);
/// What it reads as the tip of an icon: a picture, by its name or its pixels,
/// a title and a text.
type Tip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

struct Desktop {
    runtime: Runtime,
    connection: Connection,
    /// The side of the program.
    offering: Connection,
    shared: Shared,
    wishes: Receiver<Wish>,
}

fn seen(text: &str, is_watched: bool) -> Seen {
    Seen {
        text: text.to_owned(),
        is_watched,
    }
}

impl Desktop {
    fn with_an_icon() -> Self {
        let labels = Labels {
            open: "Open my_program".to_owned(),
            stop: "Stop".to_owned(),
        };
        let (sender, wishes) = mpsc::channel();
        let shared = Shared::of(&seen("Nobody <is> here", false), labels, sender);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (offering, connection) = runtime.block_on(async {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let ours = connection::Builder::unix_stream(ours)
                .server(zbus::Guid::generate())
                .p2p();
            let theirs = connection::Builder::unix_stream(theirs)
                .method_timeout(PATIENCE)
                .p2p();
            tokio::try_join!(offered(ours, &shared).build(), theirs.build()).unwrap()
        });
        Self {
            runtime,
            connection,
            offering,
            shared,
            wishes,
        }
    }

    fn proxy(&self, path: &'static str, interface: &'static str) -> Proxy<'static> {
        let to = "org.example.Program";
        self.runtime
            .block_on(Proxy::new(&self.connection, to, path, interface))
            .unwrap()
    }

    fn item(&self) -> Proxy<'static> {
        self.proxy(item::PATH, "org.kde.StatusNotifierItem")
    }

    fn menu(&self) -> Proxy<'static> {
        self.proxy(menu::PATH, "com.canonical.dbusmenu")
    }

    fn layout(&self) -> (u32, Read) {
        let all: Vec<&str> = Vec::new();
        let menu = self.menu();
        let whole = (0, -1, all);
        let asked = menu.call("GetLayout", &whole);
        self.runtime.block_on(asked).unwrap()
    }

    fn press(&self, id: i32) {
        let menu = self.menu();
        let event = (id, "clicked", Variant::from(0), 0_u32);
        let pressed = menu.call::<_, _, ()>("Event", &event);
        self.runtime.block_on(pressed).unwrap();
    }
}

#[test]
fn the_menu_says_who_is_there_and_has_what_can_be_done() {
    let desktop = Desktop::with_an_icon();

    let (_, (id, _, items)) = desktop.layout();

    assert_eq!(id, 0);
    let said: Vec<_> = items
        .into_iter()
        .map(|item| {
            let (id, mut properties, _) = Read::try_from(item).unwrap();
            let label = properties.remove("label");
            let label = label.map(|label| String::try_from(label).unwrap());
            (id, label, properties.contains_key("enabled"))
        })
        .collect();
    let text = |text: &str| Some(text.to_owned());
    // The line between them says nothing.
    assert_eq!(
        said,
        [
            (1, text("Nobody <is> here"), true),
            (2, None, false),
            (3, text("Open my__program"), false),
            (4, text("Stop"), false),
        ]
    );
}

#[test]
fn what_is_pressed_is_wished_and_a_token_is_good_for_one_window() {
    let desktop = Desktop::with_an_icon();
    let item = desktop.item();
    let tell = |method: &'static str| {
        let at = (0, 0);
        let told = item.call::<_, _, ()>(method, &at);
        desktop.runtime.block_on(told).unwrap();
    };

    let token = item.call::<_, _, ()>("ProvideXdgActivationToken", &"token");
    desktop.runtime.block_on(token).unwrap();
    tell("Activate");
    desktop.press(3);
    desktop.press(4);
    // What it says, and the line.
    desktop.press(1);
    desktop.press(2);

    let wished: Vec<_> = desktop.wishes.try_iter().collect();
    let with_token = Wish::Open(Some("token".to_owned()));
    assert_eq!(wished, [with_token, Wish::Open(None), Wish::Stop]);
}

#[test]
fn the_desktop_is_told_when_somebody_comes_and_sees_another_picture() {
    let desktop = Desktop::with_an_icon();
    let (before, _) = desktop.layout();
    let pictures = || {
        let item = desktop.item();
        let pictures = item.get_property::<Vec<(i32, i32, Vec<u8>)>>("IconPixmap");
        desktop.runtime.block_on(pictures).unwrap()
    };
    let alone = pictures();
    let mut told = zbus::MessageStream::from(&desktop.connection);

    let revision = desktop.shared.says(&seen("Zoë is watching", true));
    let signals = desktop.runtime.block_on(async {
        say_that_it_changed(&desktop.offering, revision)
            .await
            .unwrap();
        let mut names = Vec::new();
        while names.len() < 3 {
            let next = tokio::time::timeout(PATIENCE, told.next()).await;
            let message = next.unwrap().unwrap().unwrap();
            if let Some(name) = message.header().member() {
                names.push(name.to_string());
            }
        }
        names
    });

    for name in ["NewIcon", "NewToolTip", "LayoutUpdated"] {
        assert!(signals.iter().any(|signal| signal == name), "{signals:?}");
    }
    assert!(desktop.layout().0 > before);
    let watched = pictures();
    assert_eq!(watched.len(), alone.len());
    for ((width, height, pixels), alone) in watched.into_iter().zip(alone) {
        assert_eq!(i32::try_from(pixels.len()).unwrap(), 4 * width * height);
        assert_ne!(pixels, alone.2);
    }
}

#[test]
fn a_name_with_markup_in_it_is_shown_as_it_is() {
    let desktop = Desktop::with_an_icon();
    let item = desktop.item();

    let tip = item.get_property::<Tip>("ToolTip");
    let (_, _, title, text) = desktop.runtime.block_on(tip).unwrap();

    assert_eq!(title, "NiquinCast");
    assert_eq!(text, "Nobody &lt;is&gt; here");
}
