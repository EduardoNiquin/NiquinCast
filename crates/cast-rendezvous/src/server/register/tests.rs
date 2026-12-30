use std::net::Ipv4Addr;

use super::*;

/// The machine numbered `number`.
fn machine(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

/// The address numbered `number`.
fn origin(number: u8) -> Origin {
    Origin::of(Ipv4Addr::new(192, 0, 2, number).into())
}

/// What waits in `queue`, and whether its end does.
fn waiting<T>(queue: &mut mpsc::Receiver<T>) -> (Vec<T>, bool) {
    let mut taken = Vec::new();
    loop {
        match queue.try_recv() {
            Ok(message) => taken.push(message),
            Err(error) => return (taken, error == mpsc::error::TryRecvError::Disconnected),
        }
    }
}

#[test]
fn a_host_that_answers_a_client_talks_to_it_and_to_nobody_else() {
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));
    let (first, mut to_first) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    let (_second, mut to_second) = register.ask(machine(1), machine(3), origin(3)).unwrap();
    let asked = [Message::Asked(0, machine(2)), Message::Asked(1, machine(3))];
    assert_eq!(waiting(&mut to_host).0, asked);

    assert!(host.answer(0, |_| None));
    host.say(0, vec![1]);
    assert!(first.say(vec![2]));

    let told = vec![ToClient::Answered, ToClient::Words(vec![1])];
    assert_eq!(waiting(&mut to_first), (told, false));
    let told = [Message::Answer(0), Message::Words(0, vec![2])];
    assert_eq!(waiting(&mut to_host).0, told);
    assert_eq!(waiting(&mut to_second), (vec![], false));
}

#[test]
fn where_there_is_a_relay_each_is_given_its_pass_and_there_is_no_pipe() {
    let pass = |number| Pass {
        kilobits: 1,
        key: [number; 32],
        sealed: [number; crate::relay::SEALED_LEN],
    };
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));
    let (_asking, mut to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    waiting(&mut to_host);

    let relay = |client| (client == machine(2)).then(|| [pass(1), pass(2)]);
    assert!(host.answer(0, relay));

    assert_eq!(waiting(&mut to_client).0, [ToClient::Relay(pass(2))]);
    assert_eq!(waiting(&mut to_host).0, [Message::Relay(0, pass(1))]);
}

#[test]
fn nothing_goes_through_before_the_host_has_answered() {
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));
    let (asking, mut to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    waiting(&mut to_host);

    assert!(!asking.say(vec![1]));
    assert_eq!(waiting(&mut to_host).0, []);

    host.say(0, vec![2]);
    assert_eq!(waiting(&mut to_client), (vec![], true));
}

#[test]
fn a_host_that_is_not_there_is_not_asked() {
    let register = Register::default();
    assert!(register.ask(machine(1), machine(2), origin(2)).is_none());

    let (host, _queue) = register.enter(machine(1));
    assert!(register.ask(machine(1), machine(2), origin(2)).is_some());
    drop(host);
    assert!(register.ask(machine(1), machine(2), origin(2)).is_none());
    assert_eq!(register.hosts(), 0);
}

#[test]
fn a_host_that_connects_again_takes_the_place_of_its_older_connection() {
    let register = Register::default();
    let (older, mut to_older) = register.enter(machine(1));
    let (asking, mut to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    assert!(older.answer(0, |_| None));

    let (newer, mut to_newer) = register.enter(machine(1));

    // Whoever talked to the older one hears that this is over.
    assert!(waiting(&mut to_older).1);
    assert_eq!(waiting(&mut to_client), (vec![ToClient::Answered], true));
    assert!(!asking.say(vec![1]));
    // What is left of the older one harms nobody.
    let (_other, mut to_other) = register.ask(machine(1), machine(3), origin(3)).unwrap();
    assert!(!older.answer(0, |_| None));
    older.end(0);
    older.say(0, vec![1]);
    drop((older, asking));
    assert_eq!(register.hosts(), 1);
    assert_eq!(
        waiting(&mut to_newer),
        (vec![Message::Asked(0, machine(3))], false)
    );
    assert!(newer.answer(0, |_| None));
    assert_eq!(waiting(&mut to_other), (vec![ToClient::Answered], false));
}

#[test]
fn either_side_hears_when_the_other_is_done() {
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));
    let (asking, _to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    waiting(&mut to_host);
    drop(asking);
    assert_eq!(waiting(&mut to_host).0, [Message::Over(0)]);

    let (asking, mut to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    waiting(&mut to_host);
    host.end(1);
    assert!(waiting(&mut to_client).1);
    drop(asking);
    // It said so itself.
    assert_eq!(waiting(&mut to_host).0, []);
}

#[test]
fn a_pipe_carries_so_much_each_way_and_then_is_over() {
    let words = || vec![0; 1_024];
    let whole = MOST_BYTES / 1_024;
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));

    let (asking, mut to_client) = register.ask(machine(1), machine(2), origin(2)).unwrap();
    host.answer(0, |_| None);
    let carried = (0..100).take_while(|_| {
        waiting(&mut to_host);
        asking.say(words())
    });
    assert_eq!(carried.count(), whole);
    for _ in 0..whole {
        host.say(0, words());
    }
    assert_eq!(waiting(&mut to_client).0.len(), 1 + whole);
    host.say(0, words());
    assert_eq!(waiting(&mut to_client), (vec![], true));
    let over = waiting(&mut to_host).0;
    assert_eq!(over, [Message::Over(0)]);
}

#[test]
fn one_address_does_not_keep_others_from_a_host() {
    let register = Register::default();
    let (_host, mut to_host) = register.enter(machine(1));
    let ask = |from| register.ask(machine(1), machine(2), origin(from));

    let first: Vec<_> = (0..10).map_while(|_| ask(1)).collect();
    assert_eq!(first.len(), MOST_FROM_ONE_ADDRESS);
    let others: Vec<_> = (2..100).map_while(ask).collect();
    assert_eq!(first.len() + others.len(), MOST_VISITS);

    assert!(waiting(&mut to_host).0.len() <= TO_A_HOST);
    drop(first);
    assert!(ask(1).is_some());
}

#[test]
fn a_host_that_takes_nothing_is_asked_no_more_than_it_has_room_for() {
    let register = Register::default();
    let (_host, _takes_nothing) = register.enter(machine(1));

    let asked = (0..1_000)
        .filter(|_| register.ask(machine(1), machine(2), origin(1)).is_some())
        .count();

    // Each leaves a message that it asks, and one that it left.
    assert!(asked <= TO_A_HOST, "{asked}");
}

#[test]
fn a_host_is_asked_for_by_its_name_until_that_is_taken_back() {
    let register = Register::default();
    let (host, mut to_host) = register.enter(machine(1));
    let ask = |name| register.ask_by_name(name, machine(2), origin(2));
    let name = host.give_a_name().unwrap();

    let (_asking, mut to_client) = ask(name).unwrap();
    assert_eq!(
        waiting(&mut to_host).0,
        [Message::AskedByName(0, machine(2))]
    );
    // Who came to pair is given a pipe, whatever the server passes on.
    let passes = |_| panic!("a relay was made for somebody who came to pair");
    assert!(host.answer(0, passes));
    assert_eq!(waiting(&mut to_client).0, [ToClient::Answered]);

    let another = host.give_a_name().unwrap();
    assert_ne!(another, name);
    assert!(ask(name).is_none(), "the older name is good still");
    assert!(ask(another).is_some());
    host.take_the_name_back();
    assert!(ask(another).is_none());
    // Whoever had asked goes on.
    host.say(0, vec![1]);
    assert_eq!(
        waiting(&mut to_client),
        (vec![ToClient::Words(vec![1])], false)
    );
}

#[test]
fn a_name_goes_with_the_connection_of_its_host() {
    let register = Register::default();
    let ask = |name| register.ask_by_name(name, machine(2), origin(2));
    let (older, _to_older) = register.enter(machine(1));
    let first = older.give_a_name().unwrap();

    let (newer, _to_newer) = register.enter(machine(1));
    assert!(ask(first).is_none());
    // What is left of the older one gets none.
    assert_eq!(older.give_a_name(), None);
    let second = newer.give_a_name().unwrap();
    drop(older);
    assert!(ask(second).is_some());

    drop(newer);
    assert!(ask(second).is_none());
    assert!(register.state().names.is_empty(), "a name is kept");
}
