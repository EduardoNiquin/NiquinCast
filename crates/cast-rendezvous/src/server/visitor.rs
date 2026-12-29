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
                        let relay = |client| service.relays.as_ref()?.introduce(who, client);
                        if entered.answer(visit, relay) {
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
        if let Some(to_say) = &mut to_say {
            match to_say.recv().await {
                Some(ToClient::Answered) => return Message::Answer(ONLY_VISIT),
                Some(ToClient::Relay(pass)) => return Message::Relay(ONLY_VISIT, pass),
                Some(ToClient::Words(_)) | None => {}
            }
        }
        std::future::pending().await
    };
    let answer = tokio::select! {
        answered = timeout_at(asked_at + ANSWER_TIME, answered) => {
            let Ok(answer) = answered else {
                // The visit is over whether or not they take the word.
                drop(asking);
                let _ = line.say(&Message::NotThere).await;
                return;
            };
            answer
        }
        // It has left, or says something before it is its turn.
        _ = line.next() => return,
    };
    let (Some(asking), Some(mut to_say)) = (asking, to_say) else {
        return;
    };
    // With a relay the two need no pipe, and the visit is over.
    let has_a_pipe = matches!(answer, Message::Answer(_));
    if line.say(&answer).await.is_err() || !has_a_pipe {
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

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use cast_identity::Identity;
    use tokio::io::duplex;
    use tokio::time::timeout;

    use super::*;
    use crate::reach::runtime;
    use crate::server::tests::service_of;

    #[test]
    fn a_visit_that_is_not_answered_is_over_even_if_the_client_does_not_take_that() {
        let [host, client_of_it] = [1, 2].map(|number| Fingerprint::from([number; 32]));
        let origin = Origin::of(Ipv4Addr::new(192, 0, 2, 1).into());
        let service = service_of(&Identity::generate().unwrap());
        let (_entered, mut to_host) = service.register.enter(host);

        runtime().unwrap().block_on(async {
            // No message fits.
            let (_takes_nothing, stream) = duplex(1);
            let mut line = Line::over(stream);
            let told = async {
                let asked = to_host.recv().await;
                assert_eq!(asked, Some(Message::Asked(0, client_of_it)));
                timeout(ANSWER_TIME * 2, to_host.recv()).await
            };
            tokio::select! {
                () = client(&mut line, client_of_it, origin, host, &service) => {
                    panic!("the client took it");
                }
                told = told => assert_eq!(told, Ok(Some(Message::Over(0)))),
            }
        });
    }
}
