use super::*;

const MS: Duration = Duration::from_millis(1);

/// Bytes a second that each may send.
const RATE: u64 = 100_000;

fn machine(number: u8) -> cast_identity::Fingerprint {
    cast_identity::Fingerprint::from([number; 32])
}

/// The host numbered 0 and the client `number`.
fn couple(number: u8) -> Couple {
    Couple {
        host: machine(0),
        client: machine(number),
    }
}

fn holder(couple: Couple, number: u64, side: Side) -> Holder {
    Holder {
        couple,
        number,
        side,
        key: [0; KEY_LEN],
    }
}

fn address(port: u16) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, 1], port))
}

fn at(port: u16) -> End {
    End::Udp(address(port), [0; KEY_LEN])
}

/// The port that a datagram of `len` bytes from `entry` goes to.
fn goes_to(pairs: &mut Pairs, entry: Entry, len: usize, now: Instant) -> Option<u16> {
    match pairs.way_from(entry, len, now)? {
        End::Udp(address, _) => Some(address.port()),
        End::Tcp(_) => None,
    }
}

/// Pairs of which there may be `most`, of a server that has run for an hour,
/// and what the time is.
fn pairs(most: usize) -> (Pairs, Instant) {
    let started = Instant::now();
    let pairs = Pairs::new(most, RATE, started);
    (pairs, started + Duration::from_hours(1))
}

/// Has both of `couple` come, the host to `ports[0]`.
fn joined(pairs: &mut Pairs, couple: Couple, ports: [u16; 2], now: Instant) -> [Entry; 2] {
    let number = pairs.introduce(couple, now).unwrap();
    let mut enter = |side, port| {
        let entered = pairs.enter(&holder(couple, number, side), at(port), now);
        entered.unwrap().entry
    };
    [enter(Side::Host, ports[0]), enter(Side::Client, ports[1])]
}

#[test]
fn what_one_says_goes_to_the_one_it_belongs_with_and_to_nobody_else() {
    let (mut pairs, now) = pairs(2);
    let [host, client] = joined(&mut pairs, couple(1), [1, 2], now);
    let [another_host, _] = joined(&mut pairs, couple(2), [3, 4], now);

    assert_eq!(goes_to(&mut pairs, host, 100, now), Some(2));
    assert_eq!(goes_to(&mut pairs, client, 100, now), Some(1));
    assert_eq!(goes_to(&mut pairs, another_host, 100, now), Some(4));
    assert_eq!(pairs.at(address(2)), Some(client));
    assert_eq!(pairs.at(address(5)), None);
}

#[test]
fn nothing_goes_anywhere_until_both_are_there() {
    let (mut pairs, now) = pairs(1);
    let number = pairs.introduce(couple(1), now).unwrap();
    let mut enter = |side, port| {
        let holder = holder(couple(1), number, side);
        pairs.enter(&holder, at(port), now).unwrap()
    };

    let host = enter(Side::Host, 1);
    assert!(host.other.is_none());
    assert!(enter(Side::Host, 1).again);
    let client = enter(Side::Client, 2);
    assert!(client.other.is_some() && !client.again);
    assert_eq!(goes_to(&mut pairs, host.entry, 100, now), Some(2));
}

#[test]
fn a_machine_whose_address_changed_goes_on_at_the_new_one_alone() {
    let (mut pairs, now) = pairs(1);
    let [host, client] = joined(&mut pairs, couple(1), [1, 2], now);
    let number = pairs.by_couple[&couple(1)].number;

    let moved = pairs.enter(&holder(couple(1), number, Side::Client), at(9), now);

    let moved = moved.unwrap().entry;
    assert_eq!(goes_to(&mut pairs, host, 100, now), Some(9));
    assert_eq!(goes_to(&mut pairs, moved, 100, now), Some(1));
    assert_eq!(goes_to(&mut pairs, client, 100, now), None);
    assert_eq!(pairs.at(address(2)), None);
}

#[test]
fn there_are_so_many_places_and_whoever_leaves_or_falls_silent_gives_them_back() {
    let (mut pairs, now) = pairs(2);
    let [_, client] = joined(&mut pairs, couple(1), [1, 2], now);
    // These two never come.
    pairs.introduce(couple(2), now).unwrap();
    assert_eq!(pairs.introduce(couple(3), now), None);

    pairs.leave(client);
    assert!(pairs.introduce(couple(3), now).is_some());
    assert_eq!(pairs.introduce(couple(4), now + SILENCE / 2), None);
    assert!(pairs.introduce(couple(4), now + SILENCE).is_some());
    assert_eq!((pairs.len(), pairs.by_address.len()), (1, 0));
}

#[test]
fn a_place_is_kept_while_both_say_something_and_lost_when_one_does_not() {
    let (mut pairs, mut now) = pairs(1);
    let [host, client] = joined(&mut pairs, couple(1), [1, 2], now);
    for _ in 0..10 {
        now += SILENCE / 2;
        goes_to(&mut pairs, host, 100, now);
        goes_to(&mut pairs, client, 100, now);
        pairs.forget_the_silent(now);
    }
    assert_eq!(pairs.len(), 1);

    for _ in 0..2 {
        now += SILENCE / 2;
        goes_to(&mut pairs, host, 100, now);
        pairs.forget_the_silent(now);
    }
    assert_eq!((pairs.len(), pairs.by_address.len()), (0, 0));
}

#[test]
fn two_that_are_introduced_again_have_one_place_and_their_old_passes_are_worth_nothing() {
    let (mut pairs, now) = pairs(1);
    let [host, _] = joined(&mut pairs, couple(1), [1, 2], now);
    let before = pairs.by_couple[&couple(1)].number;

    let number = pairs.introduce(couple(1), now).unwrap();

    assert!(number > before);
    assert_eq!(goes_to(&mut pairs, host, 100, now), None);
    let old = holder(couple(1), before, Side::Host);
    assert!(pairs.enter(&old, at(1), now).is_none());
    let new = holder(couple(1), number, Side::Host);
    assert!(pairs.enter(&new, at(1), now).is_some());
}

#[test]
fn whoever_was_there_before_the_server_was_started_anew_comes_back_for_a_while_and_no_longer() {
    let start = Instant::now();
    let number = 7;
    let enter = |pairs: &mut Pairs, client, side, now| {
        let holder = holder(couple(client), number, side);
        pairs.enter(&holder, at(u16::from(client)), now).is_some()
    };

    let mut pairs = Pairs::new(1, RATE, start);
    assert!(enter(&mut pairs, 1, Side::Host, start));
    assert!(enter(&mut pairs, 1, Side::Client, start + MS));
    // Whoever has been introduced once more is not put out by an older pass.
    let number = pairs.introduce(couple(1), start + MS).unwrap();
    assert!(!enter(&mut pairs, 1, Side::Host, start + MS));
    assert_eq!(pairs.by_couple[&couple(1)].number, number);
    // The places are as many as ever.
    assert!(!enter(&mut pairs, 2, Side::Client, start + MS));

    let mut pairs = Pairs::new(1, RATE, start);
    assert!(!enter(&mut pairs, 1, Side::Host, start + COMING_BACK));
    assert_eq!(pairs.len(), 0);
}

#[test]
fn a_machine_that_sends_more_than_the_rate_loses_what_is_beyond_and_the_other_does_not() {
    let (mut pairs, now) = pairs(1);
    let [host, client] = joined(&mut pairs, couple(1), [1, 2], now);
    let mut passed = |entry, now| {
        (0..1_000)
            .filter(|_| goes_to(&mut pairs, entry, 1_000, now).is_some())
            .count()
    };

    // Half a second at once, one that is lent, and then as time goes by.
    assert_eq!(passed(host, now), 51);
    assert_eq!(passed(host, now + 100 * MS), 10);
    assert_eq!(passed(client, now + 100 * MS), 51);
}

#[test]
fn a_connection_that_breaks_may_be_made_again_in_the_place_it_had() {
    let (mut pairs, now) = pairs(1);
    let number = pairs.introduce(couple(1), now).unwrap();
    let by_tcp = || End::Tcp(mpsc::channel(1).0);
    let host = holder(couple(1), number, Side::Host);
    let client = holder(couple(1), number, Side::Client);
    let entry = pairs.enter(&host, at(1), now).unwrap().entry;
    let broken = pairs.enter(&client, by_tcp(), now).unwrap().entry;

    pairs.broke(broken);
    assert!(pairs.way_from(entry, 100, now).is_none());
    let again = pairs.enter(&client, by_tcp(), now).unwrap();
    assert!(again.other.is_some());
    // The old one finds out late that it broke.
    pairs.broke(broken);
    pairs.leave(broken);
    assert!(pairs.way_from(entry, 100, now).is_some());
}
