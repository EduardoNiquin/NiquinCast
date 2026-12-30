//! Clients that a host does not know: how they get to be known, and what
//! those that do not find out.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::Codec;
use cast_identity::{Code, Fingerprint, Guests, Identity, KnownHosts, Parties, Rights};
use cast_proto::{Message, PROTOCOL_VERSION, Pairing, Refusal};
use cast_render::backend::null::NullRenderer;
use cast_session::{PairError, SessionError, pair, pair_with};
use cast_transport::backend::loopback::{self, LoopbackAddress, listen};
use cast_transport::{Connection, Delivery, Received};

use crate::common::serving::{Door, Factory, ServingHost, client};
use crate::common::{PATIENCE, eventually, next_message, pass_on, start_client};

/// Room for more than any client here leaves unread.
const ROOMY: NonZeroUsize = NonZeroUsize::new(4_096).unwrap();

/// What the host proves.
const HOST: u8 = 0;
/// A client that the host has known all along.
const FRIEND: u8 = 1;
/// One that it has never seen.
const NEW: u8 = 20;

/// How long a silent client is waited for, by the protocol.
const GREETING_PATIENCE: Duration = Duration::from_secs(5);

struct Host {
    door: Door,
    factory: Arc<Factory>,
    serving: ServingHost,
    address: LoopbackAddress,
}

impl Host {
    /// A host that knows [`FRIEND`] and nobody else.
    fn serving() -> Self {
        Self::serving_only(vec![client(FRIEND)])
    }

    fn serving_only(named: Vec<Fingerprint>) -> Self {
        Self::behind(Door::of(client(HOST), named))
    }

    /// One that knows nobody and is found through `server`.
    fn told_of(server: Option<String>) -> Self {
        let mut door = Door::of(client(HOST), Vec::new());
        let guests = Arc::into_inner(door.guests).unwrap();
        door.guests = Arc::new(guests.told_of(server));
        Self::behind(door)
    }

    fn behind(door: Door) -> Self {
        let factory = Factory::of_a_test_pattern();
        let (listener, address) = listen(ROOMY);
        let serving = ServingHost::behind(&door, listener, &factory);
        Self {
            door,
            factory,
            serving,
            address,
        }
    }

    fn invite(&self, may: Rights) -> Code {
        self.invite_for(may, Guests::CODE_LIFETIME)
    }

    fn invite_for(&self, may: Rights, lasting: Duration) -> Code {
        self.door.guests.invite(may, None, lasting).unwrap()
    }

    /// Pairs as client `number`, which was given `code`.
    fn pair(&self, number: u8, code: &Code) -> Result<(), SessionError> {
        let parties = Parties {
            client: client(number),
            host: client(HOST),
        };
        pair(self.address.connect(client(number)), &parties, code).map(drop)
    }

    /// Whether client `number` is streamed to, or why not.
    fn streams_to(&self, number: u8) -> Result<Connection, Refusal> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let mut connection = greeted(&self.address, number, &[Codec::Raw]);
            match next_message(&mut connection) {
                Some(Message::Video(_)) => return Ok(connection),
                // The client before may have left just now.
                Some(Message::Refused(Refusal::Busy)) if Instant::now() < deadline => {}
                Some(Message::Refused(why)) => return Err(why),
                other => panic!("client {number} was told {other:?}"),
            }
        }
    }
}

fn say(peer: &mut Connection, message: &Message) {
    let sender = &mut peer.sender;
    sender.send(Delivery::Reliable, message.encode()).unwrap();
}

/// Connects as client `number`, which has `codecs`, and greets.
fn greeted(address: &LoopbackAddress, number: u8, codecs: &[Codec]) -> Connection {
    let mut connection = address.connect(client(number));
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: codecs.to_vec(),
        window: None,
    };
    say(&mut connection, &hello);
    let greeting = next_message(&mut connection);
    assert!(matches!(greeting, Some(Message::Hello { .. })));
    connection
}

/// What `connection` is refused for, once the frames before are read.
fn refusal(connection: &mut Connection) -> Refusal {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        match next_message(connection) {
            Some(Message::Video(_)) => {}
            Some(Message::Refused(why)) => return why,
            other => panic!("the client was told {other:?}"),
        }
    }
    panic!("the client was never refused");
}

/// A code that is not `code`.
fn another_than(code: &Code) -> Code {
    let digits = code.to_string();
    let last = if digits.ends_with('0') { "1" } else { "0" };
    let begin = &digits[..digits.len() - 1];
    format!("{begin}{last}").parse().unwrap()
}

fn is_refused(outcome: &Result<(), SessionError>, why: Refusal) -> bool {
    matches!(outcome, Err(SessionError::Refused(told)) if *told == why)
}

#[test]
fn a_client_that_is_not_known_is_told_so_and_nothing_is_opened_for_it() {
    let host = Host::serving();
    let came = Instant::now();

    // It has not even said a word.
    let mut silent = host.address.connect(client(NEW));
    let greeting = next_message(&mut silent);
    assert!(matches!(greeting, Some(Message::Hello { .. })));
    assert_eq!(refusal(&mut silent), Refusal::Unpaired);
    let took = came.elapsed();
    let ended = start_client(host.address.connect(client(NEW)), NullRenderer).finished();

    assert!(took < GREETING_PATIENCE / 2, "it was told after {took:?}");
    assert!(matches!(
        ended,
        Err(SessionError::Refused(Refusal::Unpaired))
    ));
    assert_eq!(host.factory.opened_for(), []);
    host.serving.stopped();
}

#[test]
fn a_client_with_the_right_code_is_streamed_to_from_then_on() {
    let host = Host::serving();
    let code = host.invite(Rights::Control);

    host.pair(NEW, &code).unwrap();

    let known = host.door.known().all().unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].fingerprint, client(NEW));
    assert_eq!(known[0].may, Rights::Control);
    let first = host.streams_to(NEW).unwrap();
    drop(first);
    host.streams_to(NEW).unwrap();
    host.serving.stopped();
}

#[test]
fn a_client_remembers_the_host_it_was_paired_with_and_no_other() {
    let host = Host::serving_only(Vec::new());
    let code = host.invite(Rights::Watch);
    let directory = tempfile::tempdir().unwrap();
    let known = KnownHosts::in_directory(directory.path());
    let own = Identity::generate().unwrap();
    let meet = || Ok((host.address.connect(own.fingerprint()), client(HOST)));

    let wrong = pair_with("desk:1", &another_than(&code), &own, &known, meet);
    assert!(
        matches!(
            wrong,
            Err(PairError::Pair(SessionError::Refused(Refusal::WrongCode)))
        ),
        "{wrong:?}"
    );
    assert_eq!(known.all().unwrap(), []);

    let paired = pair_with("desk:1", &code, &own, &known, meet).unwrap();
    assert_eq!(paired, client(HOST));
    let kept = known.at("desk:1").unwrap().unwrap();
    assert_eq!((kept.fingerprint, kept.server), (client(HOST), None));
    host.serving.stopped();
}

#[test]
fn a_client_that_is_paired_is_told_of_the_server_of_its_host_and_nobody_else_is() {
    let server = format!("find.example:443/{}", "5d".repeat(32));
    let own = Identity::generate().unwrap();
    for (said, understood) in [(&server[..], Some(&server)), ("find.example", None)] {
        let host = Host::told_of(Some(said.to_owned()));
        let code = host.invite(Rights::Watch);
        let directory = tempfile::tempdir().unwrap();
        let known = KnownHosts::in_directory(directory.path());
        let meet = || Ok((host.address.connect(own.fingerprint()), client(HOST)));

        let wrong = pair_with("desk:1", &another_than(&code), &own, &known, meet);
        assert!(wrong.is_err());
        pair_with("desk:1", &code, &own, &known, meet).unwrap();

        let kept = known.at("desk:1").unwrap().unwrap();
        assert_eq!(kept.server.as_ref(), understood);
        // The two know each other, whatever came of that.
        assert_eq!(kept.fingerprint, client(HOST));
        host.serving.stopped();
    }
}

#[test]
fn a_client_that_cannot_remember_a_host_does_not_spend_its_code() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("hosts.json"), "{").unwrap();
    let known = KnownHosts::in_directory(directory.path());
    let own = Identity::generate().unwrap();
    let code = "12345678".parse().unwrap();

    let outcome = pair_with("desk:1", &code, &own, &known, || panic!("it was met"));

    assert!(matches!(outcome, Err(PairError::Keep(_))), "{outcome:?}");
}

#[test]
fn a_client_pairs_while_another_is_streamed_to_which_does_not_notice() {
    let host = Host::serving();
    let mut friend = host.streams_to(FRIEND).unwrap();
    let code = host.invite(Rights::Watch);

    host.pair(NEW, &code).unwrap();

    let frame = next_message(&mut friend);
    assert!(matches!(frame, Some(Message::Video(_))), "got {frame:?}");
    // It is known now, and has to wait for its turn as anybody.
    let mut second = greeted(&host.address, NEW, &[Codec::Raw]);
    assert_eq!(refusal(&mut second), Refusal::Busy);
    host.serving.stopped();
}

#[test]
fn a_client_with_a_wrong_code_is_told_so_and_may_try_again() {
    let host = Host::serving();
    let code = host.invite(Rights::Watch);

    let wrong = host.pair(NEW, &another_than(&code));

    assert!(is_refused(&wrong, Refusal::WrongCode), "{wrong:?}");
    assert_eq!(host.streams_to(NEW).unwrap_err(), Refusal::Unpaired);
    host.pair(NEW, &code).unwrap();
    host.serving.stopped();
}

#[test]
fn a_code_that_was_guessed_wrong_too_often_is_dead_for_everybody() {
    let host = Host::serving();
    let code = host.invite(Rights::Watch);

    for number in NEW..NEW + 3 {
        let wrong = host.pair(number, &another_than(&code));
        assert!(is_refused(&wrong, Refusal::WrongCode), "{wrong:?}");
    }

    let right = host.pair(NEW, &code);
    assert!(is_refused(&right, Refusal::NotInviting), "{right:?}");
    assert_eq!(host.door.known().all().unwrap(), []);
    host.serving.stopped();
}

#[test]
fn a_code_pairs_one_client_and_no_other() {
    let host = Host::serving();
    let code = host.invite(Rights::Watch);
    host.pair(NEW, &code).unwrap();

    let second = host.pair(NEW + 1, &code);
    // Nor the first one once more, which is known and greeted as such.
    let again = host.pair(NEW, &code);

    for outcome in [second, again] {
        assert!(is_refused(&outcome, Refusal::NotInviting), "{outcome:?}");
    }
    assert_eq!(host.streams_to(NEW + 1).unwrap_err(), Refusal::Unpaired);
    host.serving.stopped();
}

#[test]
fn a_code_that_has_run_out_pairs_nobody_and_is_taken_back() {
    let host = Host::serving_only(Vec::new());
    let code = host.invite_for(Rights::Watch, Duration::ZERO);

    let late = host.pair(NEW, &code);

    assert!(is_refused(&late, Refusal::NotInviting), "{late:?}");
    // The host notices by itself, to say so.
    assert!(eventually(|| host.door.guests.is_nobody().unwrap()));
    host.serving.stopped();
}

#[test]
fn somebody_between_the_two_who_passes_everything_on_gets_nowhere() {
    /// What they prove to both, whose private key they have.
    const BETWEEN: u8 = 30;
    let host = Host::serving();
    let code = host.invite(Rights::Control);
    let (to_the_client, from_the_client) = loopback::pair(ROOMY);
    let to_the_host = host.address.connect(client(BETWEEN));
    let passing = thread::spawn(move || pass_on(to_the_host, to_the_client));

    // Each sees who it is really connected to.
    let parties = Parties {
        client: client(NEW),
        host: client(BETWEEN),
    };
    let outcome = pair(from_the_client, &parties, &code).map(drop);

    assert!(is_refused(&outcome, Refusal::WrongCode), "{outcome:?}");
    // Two greetings, two shares, a proof and a refusal.
    assert!(passing.join().unwrap() >= 6);
    assert_eq!(host.door.known().all().unwrap(), []);
    host.serving.stopped();
}

#[test]
fn somebody_who_plays_the_host_without_the_code_is_found_out() {
    let parties = Parties {
        client: client(NEW),
        host: client(HOST),
    };
    let (mut impostor, connection) = loopback::pair(ROOMY);
    let door = Door::of(client(HOST), Vec::new());
    let guessed = door.guests.invite(Rights::Watch, None, PATIENCE).unwrap();
    let real = another_than(&guessed);
    let pairing = thread::spawn(move || pair(connection, &parties, &real));

    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    say(&mut impostor, &hello);
    assert!(matches!(
        next_message(&mut impostor),
        Some(Message::Hello { .. })
    ));
    let Some(Message::Pairing(Pairing::Share(share))) = next_message(&mut impostor) else {
        panic!("the client did not begin");
    };
    let (own, _) = door
        .guests
        .answer(client(NEW), &share, Instant::now())
        .unwrap();
    say(&mut impostor, &Message::Pairing(Pairing::Share(own)));
    let Some(Message::Pairing(Pairing::Proof(proof))) = next_message(&mut impostor) else {
        panic!("the client did not go on");
    };
    // The best they can say is what they were told.
    say(&mut impostor, &Message::Pairing(Pairing::Proof(proof)));

    let outcome = pairing.join().unwrap();
    assert!(
        matches!(outcome, Err(SessionError::Unproven)),
        "{outcome:?}"
    );
}

#[test]
fn a_client_that_is_forgotten_while_it_is_streamed_to_is_told_and_streamed_to_no_more() {
    let host = Host::serving();
    let code = host.invite(Rights::Control);
    host.pair(NEW, &code).unwrap();
    let mut streamed = host.streams_to(NEW).unwrap();

    // As by a program that is started beside the host.
    let forgotten = host.door.known().forget(&client(NEW).to_string());

    assert_eq!(forgotten.unwrap().fingerprint, client(NEW));
    assert_eq!(refusal(&mut streamed), Refusal::Unpaired);
    assert_eq!(host.streams_to(NEW).unwrap_err(), Refusal::Unpaired);
    // The place is free for others.
    host.streams_to(FRIEND).unwrap();
    host.serving.stopped();
}

#[test]
fn a_client_that_is_paired_again_to_do_less_does_not_keep_what_it_had() {
    let host = Host::serving();
    let code = host.invite(Rights::Control);
    host.pair(NEW, &code).unwrap();
    let mut streamed = host.streams_to(NEW).unwrap();

    let code = host.invite(Rights::Watch);
    host.pair(NEW, &code).unwrap();

    assert_eq!(refusal(&mut streamed), Refusal::RightsChanged);
    assert_eq!(host.door.known().all().unwrap()[0].may, Rights::Watch);
    // It may still come in, with what it may do now.
    let _back = host.streams_to(NEW).unwrap();
    let holder = host.serving.place.holder();
    assert_eq!(holder, Some((client(NEW), Rights::Watch)));
    host.serving.stopped();
}

#[test]
fn nobody_who_was_paired_comes_in_once_the_list_is_damaged_and_who_is_in_stays() {
    let host = Host::serving();
    for number in [NEW, NEW + 1] {
        let code = host.invite(Rights::Watch);
        host.pair(number, &code).unwrap();
    }
    let mut streamed = host.streams_to(NEW).unwrap();

    host.door.damage();

    let mut another = greeted(&host.address, NEW + 1, &[Codec::Raw]);
    assert_eq!(refusal(&mut another), Refusal::Unpaired);
    // Longer than the host takes to look again.
    let deadline = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < deadline {
        let frame = next_message(&mut streamed);
        assert!(matches!(frame, Some(Message::Video(_))), "got {frame:?}");
    }
    drop(streamed);
    assert_eq!(host.streams_to(NEW).unwrap_err(), Refusal::Unpaired);
    host.serving.stopped();
}

#[test]
fn a_client_of_an_older_version_learns_that_from_the_first_word_of_its_host() {
    let host = Host::serving();
    // Also while somebody new could come in, whom the host listens to.
    for inviting in [false, true] {
        if inviting {
            host.invite(Rights::Watch);
        }
        let mut old = host.address.connect(client(NEW));
        let hello = Message::Hello {
            version: PROTOCOL_VERSION - 1,
            codecs: vec![Codec::Raw],
            window: None,
        };
        say(&mut old, &hello);

        let Received::Message(greeting, _) = old.receiver.recv(PATIENCE).unwrap() else {
            panic!("the greeting did not come");
        };
        // By the bytes, as a program reads them that was built long before.
        assert_eq!(greeting[..5], *b"\x01NQCT");
        assert_eq!(greeting[5..7], PROTOCOL_VERSION.to_le_bytes());
    }
    assert_eq!(host.factory.opened_for(), []);
    host.serving.stopped();
}

#[test]
fn a_new_client_meets_a_host_of_an_older_version_and_says_which_to_update() {
    let (mut old, connection) = loopback::pair(ROOMY);
    let hello = Message::Hello {
        version: PROTOCOL_VERSION - 1,
        codecs: Vec::new(),
        window: None,
    };
    say(&mut old, &hello);
    let parties = Parties {
        client: client(NEW),
        host: client(HOST),
    };

    let outcome = pair(connection, &parties, &"12345678".parse().unwrap());

    let told = outcome.unwrap_err().to_string();
    assert!(told.contains("update the program on the other"), "{told}");
}

#[test]
fn strangers_that_do_not_leave_do_not_keep_out_who_is_known() {
    let host = Host::serving();
    host.invite(Rights::Watch);
    // More than a host attends to, and none says a word.
    let strangers: Vec<_> = (0..20)
        .map(|number| host.address.connect(client(100 + number)))
        .collect();

    let came = Instant::now();
    let friend = host.streams_to(FRIEND);

    assert!(friend.is_ok(), "the friend was told {friend:?}");
    let took = came.elapsed();
    assert!(took < GREETING_PATIENCE / 2, "it waited {took:?}");
    drop(strangers);
    host.serving.stopped();
}

#[test]
fn steps_that_come_out_of_turn_end_the_pairing_and_cost_no_guess() {
    let host = Host::serving();
    let code = host.invite(Rights::Watch);
    for _ in 0..5 {
        let mut hasty = greeted(&host.address, NEW, &[]);
        say(&mut hasty, &Message::Pairing(Pairing::Proof([0; 32])));
        assert_eq!(hung_up(&mut hasty), None);

        let mut malformed = greeted(&host.address, NEW, &[]);
        say(&mut malformed, &Message::Pairing(Pairing::Share([0; 33])));
        assert_eq!(hung_up(&mut malformed), None);
    }

    host.pair(NEW, &code).unwrap();
    host.serving.stopped();
}

/// Waits for the host to drop `connection`, or returns what it said.
fn hung_up(connection: &mut Connection) -> Option<Received> {
    connection.receiver.recv(PATIENCE).ok()
}

#[test]
fn a_fingerprint_that_the_user_named_needs_no_code() {
    let host = Host::serving();

    host.streams_to(FRIEND).unwrap();

    let opened: Vec<Fingerprint> = host.factory.opened_for();
    assert_eq!(opened, [client(FRIEND)]);
    assert_eq!(host.door.known().all().unwrap(), []);
    host.serving.stopped();
}
