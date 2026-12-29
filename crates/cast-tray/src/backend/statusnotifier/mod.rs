//! An icon by `StatusNotifierItem`, over the session bus of D-Bus: KDE shows
//! them, and others with an extension.
//!
//! The program offers the icon ([`item`]) and its menu ([`menu`]) to whoever
//! asks, and tells the *watcher* of the desktop that they are there. Somebody
//! who comes is announced as a notification, which every desktop has.

mod item;
mod menu;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use tokio::runtime::Runtime;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, Proxy, Variant, connection};

use self::item::Notifier;
use self::menu::Menu;
use crate::{Icon, Labels, Seen, TrayError, Wish};

const NAME: &str = "NiquinCast";

/// Name, path and interface of what knows all icons.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// How long the desktop may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// An icon that is offered to the desktop.
pub(super) struct Item {
    /// There until this is dropped.
    runtime: Option<Runtime>,
    connection: Connection,
    shared: Shared,
    has_a_place: Arc<AtomicBool>,
    announced: Arc<Announced>,
}

impl Item {
    pub(super) fn shown(
        seen: &Seen,
        labels: Labels,
        wishes: Sender<Wish>,
    ) -> Result<Self, TrayError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-icon")
            .enable_all()
            .build()
            .map_err(|error| TrayError::Backend(error.into()))?;
        let shared = Shared::of(seen, labels, wishes);
        let builder = connection::Builder::session().method_timeout(PATIENCE);
        let connection = runtime
            .block_on(offered(builder, &shared).build())
            .map_err(|error| TrayError::Backend(error.into()))?;
        let has_a_place = Arc::new(AtomicBool::new(false));
        runtime.spawn({
            let (connection, has_a_place) = (connection.clone(), Arc::clone(&has_a_place));
            async move {
                if let Err(error) = stay_registered(&connection, &has_a_place).await {
                    tracing::warn!(%error, "the icon has no place on the desktop");
                }
            }
        });
        Ok(Self {
            runtime: Some(runtime),
            connection,
            shared,
            has_a_place,
            announced: Arc::default(),
        })
    }

    fn spawn(&self, what: impl Future<Output = zbus::Result<()>> + Send + 'static) {
        if let Some(runtime) = &self.runtime {
            runtime.spawn(async move {
                if let Err(error) = what.await {
                    tracing::debug!(%error, "the desktop was not told");
                }
            });
        }
    }
}

impl Icon for Item {
    fn show(&mut self, seen: &Seen) {
        let revision = self.shared.says(seen);
        let connection = self.connection.clone();
        self.spawn(async move { say_that_it_changed(&connection, revision).await });
        if !seen.is_watched {
            let (connection, announced) = (self.connection.clone(), Arc::clone(&self.announced));
            self.spawn(async move { announced.withdraw(&connection).await });
        }
    }

    fn announce(&mut self, seen: &Seen) {
        let (connection, announced) = (self.connection.clone(), Arc::clone(&self.announced));
        // Without an icon it is all there is to see, and it stays.
        let stays = !self.has_a_place();
        let text = seen.text.clone();
        self.spawn(async move { announced.say(&connection, &text, stays).await });
    }

    fn has_a_place(&self) -> bool {
        self.has_a_place.load(Ordering::Relaxed)
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        // The icon goes with the connection. What was announced does not.
        let last = async { self.announced.withdraw(&self.connection).await };
        let _ = runtime.block_on(async { tokio::time::timeout(PATIENCE / 10, last).await });
        runtime.shutdown_background();
    }
}

/// `builder`, for a connection on which the icon and its menu are found.
fn offered<'a>(builder: connection::Builder<'a>, shared: &Shared) -> connection::Builder<'a> {
    builder
        .serve_at(item::PATH, Notifier(shared.clone()))
        .serve_at(menu::PATH, Menu(shared.clone()))
}

async fn say_that_it_changed(connection: &Connection, revision: u32) -> zbus::Result<()> {
    item::has_changed(&SignalEmitter::new(connection, item::PATH)?).await?;
    menu::has_changed(&SignalEmitter::new(connection, menu::PATH)?, revision).await
}

/// Tells the watcher of the desktop of the icon, and again whenever another
/// takes its place, as when the panel of the desktop was started again.
async fn stay_registered(connection: &Connection, has_a_place: &AtomicBool) -> zbus::Result<()> {
    let watcher = Proxy::new(connection, WATCHER, WATCHER_PATH, WATCHER).await?;
    let mut owners = watcher.receive_owner_changed().await?;
    loop {
        let is_there = register(connection).await;
        has_a_place.store(is_there, Ordering::Relaxed);
        if owners.next().await.is_none() {
            return Ok(());
        }
    }
}

/// Whether the watcher knows of the icon now, and somebody shows what it
/// knows.
async fn register(connection: &Connection) -> bool {
    let known = async {
        let watcher = Proxy::new(connection, WATCHER, WATCHER_PATH, WATCHER).await?;
        // By its path it is one of this very connection, which needs no name.
        watcher
            .call::<_, _, ()>("RegisterStatusNotifierItem", &item::PATH)
            .await?;
        watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .await
    };
    known.await.unwrap_or_else(|error| {
        tracing::debug!(%error, "nobody shows icons on this desktop");
        false
    })
}

/// The notification that somebody is there.
#[derive(Default)]
struct Announced {
    /// What the desktop knows it by. None is 0.
    id: AtomicU32,
}

impl Announced {
    const SERVICE: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    /// Says `text`, in the place of what was said before, and for good if it
    /// `stays`.
    async fn say(&self, connection: &Connection, text: &str, stays: bool) -> zbus::Result<()> {
        /// How long it is seen: as long as the desktop finds right, or until
        /// it is closed.
        const USUAL: i32 = -1;
        const FOR_GOOD: i32 = 0;
        /// Those that are critical stay on every desktop.
        const NORMAL: u8 = 1;
        const CRITICAL: u8 = 2;

        let hints = HashMap::from([
            ("desktop-entry", Variant::from("niquincast")),
            (
                "urgency",
                Variant::from(if stays { CRITICAL } else { NORMAL }),
            ),
        ]);
        let how_long = if stays { FOR_GOOD } else { USUAL };
        let before = self.id.load(Ordering::Relaxed);
        let no_actions: Vec<&str> = Vec::new();
        // The text is the title, in which no desktop looks for markup.
        let notification = (
            NAME,
            before,
            "niquincast",
            text,
            "",
            no_actions,
            hints,
            how_long,
        );
        let desktop = Proxy::new(connection, Self::SERVICE, Self::PATH, Self::SERVICE).await?;
        let id = desktop.call("Notify", &notification).await?;
        self.id.store(id, Ordering::Relaxed);
        Ok(())
    }

    /// Takes back what was said, which is true no more.
    async fn withdraw(&self, connection: &Connection) -> zbus::Result<()> {
        let id = self.id.swap(0, Ordering::Relaxed);
        if id == 0 {
            return Ok(());
        }
        let desktop = Proxy::new(connection, Self::SERVICE, Self::PATH, Self::SERVICE).await?;
        desktop.call("CloseNotification", &id).await
    }
}

/// What the icon and its menu say, and where their wishes go.
#[derive(Clone)]
struct Shared {
    labels: Arc<Labels>,
    said: Arc<Mutex<Said>>,
}

struct Said {
    seen: Seen,
    /// Counts what was said, for a desktop to know which it has.
    revision: u32,
    /// What allows the next window to come to the front.
    token: Option<String>,
    wishes: Sender<Wish>,
}

impl Shared {
    fn of(seen: &Seen, labels: Labels, wishes: Sender<Wish>) -> Self {
        Self {
            labels: Arc::new(labels),
            said: Arc::new(Mutex::new(Said {
                seen: seen.clone(),
                revision: 1,
                token: None,
                wishes,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seen(&self) -> Seen {
        self.lock().seen.clone()
    }

    fn revision(&self) -> u32 {
        self.lock().revision
    }

    /// Says `seen` from now on, and returns which revision that is.
    fn says(&self, seen: &Seen) -> u32 {
        let mut said = self.lock();
        said.seen.clone_from(seen);
        said.revision = said.revision.wrapping_add(1);
        said.revision
    }

    fn may_come_forward_with(&self, token: String) {
        self.lock().token = Some(token);
    }

    fn open(&self) {
        // It is good for one window.
        let token = self.lock().token.take();
        self.wish(Wish::Open(token));
    }

    fn wish(&self, wish: Wish) {
        // Nobody may listen any more: the program ends.
        let _ = self.lock().wishes.send(wish);
    }
}
