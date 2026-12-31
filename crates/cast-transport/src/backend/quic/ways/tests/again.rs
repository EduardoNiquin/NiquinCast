//! What becomes of a first way that is lost while there is a direct path.

use super::super::again::{Claim, Key, TAKEN};
use super::*;

/// Longer than the silence after which QUIC gives up a connection.
const UNTIL_LOST: Duration = Duration::from_secs(6);

/// Whether the first way carries what a connection says all the time by each
/// that it has.
fn first_is_used(machines: &Machines) -> bool {
    let carried = || machines.first.totals().to_client.forwarded;
    let before = carried();
    // More than a handshake takes.
    eventually(|| carried() > before + 40)
}

#[test]
fn a_first_way_that_was_lost_is_there_again_when_the_path_dies() {
    let mut machines = count_while(Machines::connected(), |machines| {
        cut(&machines.first);
        thread::sleep(UNTIL_LOST);
        mend(&machines.first);
        assert!(first_is_used(machines), "it was not made again");

        cut(&machines.path);
        thread::sleep(NOTICED / 2);
        // The searches go on where they were, over another connection.
        mend(&machines.path);
        assert!(machines.go_by_the_path(), "the path was not taken again");
    });

    assert!(machines.host.sender.was_interrupted());
}

#[test]
fn a_first_way_that_is_lost_twice_is_made_again_twice() {
    count_while(Machines::connected(), |machines| {
        for _ in 0..2 {
            cut(&machines.first);
            thread::sleep(UNTIL_LOST);
            mend(&machines.first);
            assert!(first_is_used(machines), "it was not made again");
        }
        cut(&machines.path);
        thread::sleep(NOTICED / 2);
    });
}

#[test]
fn searches_over_a_first_way_made_again_are_numbered_from_the_last_before_it() {
    let (client, _host) = RawClient::connected();
    let claim = Claim {
        searches: 5,
        ..client.claim()
    };
    let connection = client.path.connection.clone();
    let from_the_start = Searched::from_the_start(connection.clone());
    let again = claim.go_on_over(connection.clone()).unwrap();

    // The first stream has the claim, and counts as the fifth. A path has room
    // for those that go one way.
    let opened = client
        .endpoint
        .runtime
        .block_on(async { tokio::time::timeout(PATIENCE, connection.open_uni()).await });
    let stream = opened.unwrap().unwrap();

    let number = from_the_start.number_of(&stream).unwrap();
    assert_eq!(again.number_of(&stream), Some(number + 4));
}

/// How a host took a claim: with what it answered, or how it closed.
type Taken = Result<Vec<u8>, quinn::ConnectionError>;

impl RawClient {
    /// The claim that is right for this one.
    fn claim(&self) -> Claim {
        Claim {
            key: Key::of(&self.first).unwrap(),
            searches: self.path.number,
        }
    }

    /// Comes back, proves `identity` and says `said`.
    fn says_again(&self, identity: &Identity, said: &[u8]) -> (quinn::Connection, Taken) {
        let config = tls::client_again(self.host, identity, LIMITS).unwrap();
        self.endpoint.runtime.block_on(async {
            let connecting = self
                .endpoint
                .quic
                .connect_with(config, self.address, SERVER_NAME);
            let connection = connecting.unwrap().await.unwrap();
            let answered = async {
                let (mut send, mut receive) = connection.open_bi().await?;
                // What is refused may be before it is said.
                let _ = send.write_all(said).await;
                let _ = send.finish();
                match receive.read_to_end(TAKEN.len()).await {
                    Ok(answer) => Ok(answer),
                    Err(_) => Err(connection.closed().await),
                }
            };
            let answer = tokio::time::timeout(PATIENCE, answered).await.unwrap();
            (connection, answer)
        })
    }
}

fn was_left(end: Option<quinn::ConnectionError>) -> bool {
    matches!(end, Some(quinn::ConnectionError::ApplicationClosed(close))
        if close.error_code == CLOSE_MOVED)
}

#[test]
fn a_client_that_is_back_has_its_first_way_replaced_although_nobody_missed_it() {
    let (client, mut host) = RawClient::connected();

    let (again, taken) = client.says_again(&client.identity, &client.claim().write());

    assert_eq!(taken.unwrap(), TAKEN);
    assert!(eventually(|| was_left(client.first.close_reason())));
    assert_eq!(client.path.connection.close_reason(), None);
    // Without the path what the host says comes by the new one.
    client.path.connection.close(CLOSE_MOVED, b"");
    assert!(interrupted_after(&mut host).is_some());
    host.sender.send(Delivery::Reliable, vec![7]).unwrap();
    let came = client.endpoint.runtime.block_on(async {
        tokio::time::timeout(PATIENCE, again.accept_uni())
            .await
            .map(|stream| stream.is_ok())
    });
    assert_eq!(came, Ok(true));
}

#[test]
fn whoever_does_not_belong_to_a_connection_is_not_taken_for_its_client() {
    let (client, host) = RawClient::connected();
    let right = client.claim();
    let another = Identity::generate().unwrap();
    let of_another_connection = Claim {
        key: Key::of(&client.path.connection).unwrap(),
        ..right
    };
    let no_search = Claim {
        searches: 0,
        ..right
    };
    let mut longer = right.write().to_vec();
    longer.push(0);

    for (what, identity, said) in [
        ("another identity", &another, &right.write()[..]),
        (
            "another key",
            &client.identity,
            &of_another_connection.write(),
        ),
        ("no search", &client.identity, &no_search.write()),
        ("too little", &client.identity, &right.write()[1..]),
        ("too much", &client.identity, &longer),
        ("nothing", &client.identity, &[]),
    ] {
        let (_, taken) = client.says_again(identity, said);

        assert!(was_left(taken.err()), "{what}");
        assert_eq!(client.first.close_reason(), None, "{what}");
    }

    client.known.store(false, Ordering::Relaxed);
    let (_, taken) = client.says_again(&client.identity, &right.write());
    assert!(was_left(taken.err()), "one that was forgotten");
    client.known.store(true, Ordering::Relaxed);

    drop(host);
    assert!(eventually(|| client.first.close_reason().is_some()));
    let (_, taken) = client.says_again(&client.identity, &right.write());
    assert!(was_left(taken.err()), "a connection that is over");
}

#[test]
fn a_number_that_a_path_has_had_is_given_to_no_other() {
    let (client, _host) = RawClient::connected();
    let after = |searches| Claim {
        searches,
        ..client.claim()
    };

    let (_, taken) = client.says_again(&client.identity, &after(5).write());
    assert_eq!(taken.unwrap(), TAKEN);

    let (_, taken) = client.says_again(&client.identity, &after(4).write());
    assert!(was_left(taken.err()));
}

#[test]
fn a_connection_that_has_ended_is_not_begun_again() {
    let (client, _host) = RawClient::connected();
    let (queue, _events) = Queue::within(LIMITS);
    let runtime = client.endpoint.runtime.handle();
    let (first, claim) = (client.first.clone(), client.claim());
    let ways = Ways::beginning_with(first.clone(), By::Address, runtime, queue, LIMITS, PATIENCE);
    let _context = runtime.enter();

    assert!(ways.begin_again(first.clone(), claim));
    ways.finish(Ok(()));
    assert!(!ways.begin_again(first, claim));
}

#[test]
fn clients_that_are_back_do_not_wait_among_those_to_be_accepted() {
    let (mut client, _host) = RawClient::connected();
    let claim = client.claim().write();

    // More than may wait from one address.
    for _ in 0..6 {
        let (_, taken) = client.says_again(&client.identity, &claim);
        assert_eq!(taken.unwrap(), TAKEN);
    }

    let nobody = client.listener.accept(Duration::from_millis(100));
    assert!(nobody.is_none(), "one that is back was taken for a new one");
}
