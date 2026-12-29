//! One connection to the server, once it is known who it is and what they
//! came for.

use std::time::Duration;

use cast_core::origin::Origin;
use cast_identity::Fingerprint;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout_at};

use super::Service;
use super::limits::Pace;
use super::register::ToClient;
use crate::line::Line;
use crate::message::{ANSWER_TIME, Message, ONLY_VISIT, SILENCE};

/// How long a client may talk to a host through the server. What the two
/// have to agree on takes seconds, thirty at the worst.
const VISIT_TIME: Duration = Duration::from_secs(40);

/// How many messages a host may send at once, and how often after that. It
/// says that it is there every ten seconds, and some twenty things to each
/// client.
const HOST_BURST: u32 = 400;
const HOST_PACE: Duration = Duration::from_millis(50);

/// Attends to the host that proved `who` for as long as it is there.
pub(super) async fn host(
    line: &mut Line<impl AsyncRead + AsyncWrite + Unpin>,
    who: Fingerprint,
    service: &Service,
) {
    let (entered, mut to_say) = service.register.enter(who);
    let mut pace = Pace::default();
    let mut heard_at = Instant::now();
    loop {
        let said = tokio::select! {
            message = to_say.recv() => {
                // The host has connected again.
                let Some(message) = message else { return };
                message
            }
            came = timeout_at(heard_at + SILENCE, line.next()) => {
                let Ok(Ok(message)) = came else { return };
                heard_at = Instant::now();
                if !pace.allow(heard_at, HOST_BURST, HOST_PACE) {
                    return;
                }
                match message {
                    Message::Beat => Message::Beat,
                    Message::Answer(visit) => {
                        if entered.answer(visit) {
                            service.census.answered();
                        }
                        continue;
                    }
                    Message::Words(visit, words) => {
                        entered.say(visit, words);
                        continue;
                    }
                    Message::Over(visit) => {
                        entered.end(visit);
                        continue;
                    }
                    _ => return,
                }
            }
        };
        if line.say(&said).await.is_err() {
            return;
        }
    }
}

/// Asks `host` for the client that proved `who` and is from `origin`, and
/// carries what they say if it answers.
///
/// Whoever is not answered is told so at one and the same time after they
/// asked, whether the host is not there, does not know them, or was asked too
/// often: they learn nothing from it.
pub(super) async fn client(
    line: &mut Line<impl AsyncRead + AsyncWrite + Unpin>,
    who: Fingerprint,
    origin: Origin,
    host: Fingerprint,
    service: &Service,
) {
    let asked_at = Instant::now();
    service.census.asked();
    let asking = service.register.ask(host, who, origin);
    let (asking, mut to_say) = asking.unzip();
    let answered = async {
        if let Some(to_say) = &mut to_say
            && let Some(ToClient::Answered) = to_say.recv().await
        {
            return;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        answered = timeout_at(asked_at + ANSWER_TIME, answered) => {
            if answered.is_err() {
                let _ = line.say(&Message::NotThere).await;
                return;
            }
        }
        // It has left, or says something before it is its turn.
        _ = line.next() => return,
    }
    let (Some(asking), Some(mut to_say)) = (asking, to_say) else {
        return;
    };
    if line.say(&Message::Answer(ONLY_VISIT)).await.is_err() {
        return;
    }

    let talking = async {
        loop {
            tokio::select! {
                said = to_say.recv() => {
                    let Some(ToClient::Words(words)) = said else { return };
                    if line.say(&Message::Words(ONLY_VISIT, words)).await.is_err() {
                        return;
                    }
                }
                came = line.next() => {
                    let Ok(Message::Words(ONLY_VISIT, words)) = came else { return };
                    if !asking.say(words) {
                        return;
                    }
                }
            }
        }
    };
    let _ = timeout_at(asked_at + VISIT_TIME, talking).await;
}
