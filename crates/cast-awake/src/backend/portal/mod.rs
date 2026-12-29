//! The portal of a Linux desktop, which keeps it from suspending by itself for
//! a program that says why. It asks its user nothing.
//!
//! It is what a host gets the screen from, so it is there wherever there is
//! something to stream. The desktop does what it says in its own way: KDE and
//! GNOME both know it.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::time::Duration;

use tokio::runtime::Runtime;
use zbus::{Connection, OwnedObjectPath, Proxy, Variant, connection};

use crate::{AwakeError, Extent, Hold};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const INHIBIT: &str = "org.freedesktop.portal.Inhibit";
/// What the desktop keeps for as long as something is asked of it.
const REQUEST: &str = "org.freedesktop.portal.Request";

/// The bits by which the portal knows what is not to happen.
const SUSPEND: u32 = 4;
const IDLE: u32 = 8;

/// How long the desktop may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// What the desktop was told, until this is dropped.
pub(super) struct Inhibition {
    runtime: Runtime,
    /// The desktop forgets what it was told by a program that is gone, so it
    /// is as good for one that crashes.
    connection: Connection,
    request: OwnedObjectPath,
}

impl Inhibition {
    pub(super) fn of(extent: Extent, why: &str) -> Result<Self, AwakeError> {
        Self::over(connection::Builder::session(), extent, why)
    }

    fn over(
        desktop: connection::Builder<'_>,
        extent: Extent,
        why: &str,
    ) -> Result<Self, AwakeError> {
        // One thread is plenty: it only carries a few messages.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-awake")
            .enable_all()
            .build()
            .map_err(|error| AwakeError::Backend(error.into()))?;
        let told = runtime.block_on(async {
            let connection = desktop.method_timeout(PATIENCE).build().await?;
            let request = ask(&connection, extent, why).await?;
            Ok::<_, zbus::Error>((connection, request))
        });
        let (connection, request) = told.map_err(|error| AwakeError::Backend(error.into()))?;
        Ok(Self {
            runtime,
            connection,
            request,
        })
    }
}

impl Hold for Inhibition {}

impl Drop for Inhibition {
    fn drop(&mut self) {
        let goodbye = async {
            let request = Proxy::new(&self.connection, PORTAL, &self.request, REQUEST).await?;
            request.call::<_, _, ()>("Close", &()).await
        };
        // The desktop finds out by the connection too, only later.
        if let Err(error) = self.runtime.block_on(goodbye) {
            tracing::debug!(%error, "the desktop was not told that it may sleep");
        }
    }
}

/// Tells the desktop to keep `extent`, and returns by what it is let go of.
async fn ask(connection: &Connection, extent: Extent, why: &str) -> zbus::Result<OwnedObjectPath> {
    let flags = match extent {
        Extent::Machine => SUSPEND,
        Extent::WithItsScreen => SUSPEND | IDLE,
    };
    let options = HashMap::from([("reason", Variant::from(why))]);
    let no_window = "";
    let portal = Proxy::new(connection, PORTAL, PORTAL_PATH, INHIBIT).await?;
    portal.call("Inhibit", &(no_window, flags, options)).await
}
