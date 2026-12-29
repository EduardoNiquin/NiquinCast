//! How the server is doing, for whoever runs it: counts, and nobody's name.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::time::sleep;

use super::Service;
use super::relays::Doing;

/// How often it is said, if there is anything to say.
const REPORT_INTERVAL: Duration = Duration::from_mins(10);

/// What has happened since it was last said.
#[derive(Debug, Default)]
pub(super) struct Census {
    asked: AtomicU64,
    answered: AtomicU64,
    turned_away: AtomicU64,
}

impl Census {
    /// A client asked for a host.
    pub(super) fn asked(&self) {
        self.asked.fetch_add(1, Ordering::Relaxed);
    }

    /// A host answered a client.
    pub(super) fn answered(&self) {
        self.answered.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether a host has answered since it was last said.
    #[cfg(test)]
    pub(super) fn has_seen_answers(&self) -> bool {
        self.answered.load(Ordering::Relaxed) > 0
    }

    /// Somebody was let go of: they came too often, there was no place, or
    /// they did not say what a host or a client says.
    pub(super) fn turned_away(&self) {
        self.turned_away.fetch_add(1, Ordering::Relaxed);
    }
}

/// Says what the relay did, if it did anything.
fn say_what_was_relayed(doing: Doing) {
    let Doing {
        streams,
        passed,
        of_this_month,
    } = doing;
    if streams > 0 || passed > 0 {
        tracing::info!(
            streams,
            megabytes = passed / 1_000_000,
            megabytes_this_month = of_this_month / 1_000_000,
            "the relay: streams it passes on now, what it passed on in the last ten minutes, and \
             what left the server for it this month"
        );
    }
}

/// Says now and then how `service` is doing.
pub(super) async fn report(service: Arc<Service>) {
    let mut hosts_before = 0;
    loop {
        sleep(REPORT_INTERVAL).await;
        let hosts = service.register.hosts();
        let since = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
        let Census {
            asked,
            answered,
            turned_away,
        } = &service.census;
        let (asked, answered, turned_away) = (since(asked), since(answered), since(turned_away));
        if hosts != hosts_before || asked + answered + turned_away > 0 {
            tracing::info!(
                hosts,
                asked,
                answered,
                turned_away,
                "the last ten minutes: hosts that are there, clients that asked, those that \
                 a host answered, and connections let go of"
            );
        }
        hosts_before = hosts;
        if let Some(relays) = &service.relays {
            say_what_was_relayed(relays.doing());
        }
    }
}
