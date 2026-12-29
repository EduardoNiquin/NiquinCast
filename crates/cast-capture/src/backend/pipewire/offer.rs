//! What the desktop portal offers, read without asking for any of it: its
//! user sees nothing.

use std::time::Duration;

use ashpd::desktop::screencast::{Screencast, SourceType};

use crate::CaptureError;

/// How long the portal gets to answer. It may have to be started first.
const PATIENCE: Duration = Duration::from_secs(5);

/// Finds out whether the desktop offers its screens to programs.
///
/// # Errors
///
/// Returns [`CaptureError::Backend`] when it does not, or cannot be asked.
pub(in crate::backend) fn offered() -> Result<(), CaptureError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| CaptureError::Backend(Box::new(error)))?;
    let sources = runtime
        .block_on(async { tokio::time::timeout(PATIENCE, sources()).await })
        .map_err(|_| CaptureError::Backend("the desktop portal does not answer".into()))?
        .map_err(|error| CaptureError::Backend(Box::new(error)))?;
    enough(sources)
}

/// What the portal says it can show a program.
async fn sources() -> Result<SourceType, ashpd::Error> {
    let desktop = ashpd::zbus::Connection::session().await?;
    let portal = Screencast::with_connection(desktop).await?;
    portal.available_source_types().await
}

/// A desktop may offer windows alone.
fn enough(sources: SourceType) -> Result<(), CaptureError> {
    if sources.contains(SourceType::MONITOR) {
        Ok(())
    } else {
        Err(CaptureError::Backend(
            "the desktop offers no whole screen".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_has_to_offer_whole_screens() {
        assert!(enough(SourceType::MONITOR | SourceType::WINDOW).is_ok());
        assert!(enough(SourceType::WINDOW).is_err());
        assert!(enough(SourceType::empty()).is_err());
    }
}
