//! What the desktop is told, over a connection to one without a bus.

use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};

use zbus::{ObjectServer, OwnedVariant, interface};

use super::*;

const REQUEST_PATH: &str = "/org/freedesktop/portal/desktop/request/1_1/t";

#[derive(Debug, PartialEq, Eq)]
enum Told {
    /// For which window, what, and why.
    Inhibit(String, u32, String),
    Close,
}

struct Desktop(Sender<Told>);

#[interface(name = "org.freedesktop.portal.Inhibit")]
impl Desktop {
    async fn inhibit(
        &self,
        window: String,
        flags: u32,
        mut options: HashMap<String, OwnedVariant>,
        #[zbus(object_server)] objects: &ObjectServer,
    ) -> OwnedObjectPath {
        let why = options.remove("reason").unwrap();
        let told = Told::Inhibit(window, flags, String::try_from(why).unwrap());
        self.0.send(told).unwrap();
        let request = Request(self.0.clone());
        objects.at(REQUEST_PATH, request).await.unwrap();
        OwnedObjectPath::try_from(REQUEST_PATH).unwrap()
    }
}

struct Request(Sender<Told>);

#[interface(name = "org.freedesktop.portal.Request")]
impl Request {
    fn close(&self) {
        self.0.send(Told::Close).unwrap();
    }
}

/// Has a desktop keep `extent`. It goes on until the runtime is dropped.
fn kept(extent: Extent) -> (Inhibition, Receiver<Told>, Runtime) {
    let (sender, told) = mpsc::channel();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.spawn(async move {
        let desktop = connection::Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .serve_at(PORTAL_PATH, Desktop(sender))
            .build()
            .await
            .unwrap();
        // For as long as anybody is there.
        std::future::pending::<()>().await;
        drop(desktop);
    });
    let desktop = connection::Builder::unix_stream(ours).p2p();
    let kept = Inhibition::over(desktop, extent, "Somebody is here").unwrap();
    (kept, told, runtime)
}

#[test]
fn the_desktop_is_told_what_to_keep_and_why_and_when_it_is_over() {
    for (extent, flags) in [(Extent::Machine, 4), (Extent::WithItsScreen, 12)] {
        let (kept, told, _desktop) = kept(extent);

        let first = told.recv_timeout(PATIENCE).unwrap();
        let why = "Somebody is here".to_owned();
        assert_eq!(first, Told::Inhibit(String::new(), flags, why));
        assert!(told.try_recv().is_err());

        drop(kept);
        assert_eq!(told.recv_timeout(PATIENCE).unwrap(), Told::Close);
    }
}

#[test]
fn a_desktop_that_is_not_there_is_an_error() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    drop(theirs);

    let failed = Inhibition::over(
        connection::Builder::unix_stream(ours).p2p(),
        Extent::Machine,
        "",
    );

    assert!(matches!(failed, Err(AwakeError::Backend(_))));
}
