use super::*;
use crate::backend::quic::code::Encoder;

const LIMITS: ReceiveLimits = ReceiveLimits {
    reliable: 1_000,
    unreliable: 100_000,
    tailroom: 0,
};
const TIMING: Timing = Timing {
    reorder: Duration::from_millis(10),
    retry: Duration::from_millis(100),
};
/// What a datagram of these tests carries after its header.
const ROOM: usize = 1_000;

/// The datagrams of message `number`, of `len` bytes, with `parity`
/// fragments of parity.
fn cut(number: u32, len: usize, parity: usize) -> (Vec<u8>, Vec<Bytes>) {
    let message: Vec<u8> = (0..len)
        .map(|index| index.to_le_bytes()[1] ^ 0x5A)
        .collect();
    let shape = Shape::cut(len, ROOM, |_| parity).unwrap();
    let datagrams = Encoder::default().fragments(number, &message, shape);
    (message, datagrams)
}

/// Hands `datagrams` over, in this order, and returns what they completed.
fn take_all(
    assembly: &mut Assembly,
    datagrams: impl IntoIterator<Item = Bytes>,
    now: Instant,
) -> Vec<Vec<u8>> {
    datagrams
        .into_iter()
        .filter_map(|datagram| assembly.take(&datagram, now, TIMING).unwrap())
        .collect()
}

#[test]
fn a_message_completes_with_its_last_data_fragment() {
    let mut assembly = Assembly::new(LIMITS);
    let (message, datagrams) = cut(0, 2_500, 1);
    let now = Instant::now();

    assert_eq!(assembly.take(&datagrams[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[1], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[2], now, TIMING), Ok(Some(message)));
    // The parity it did not need is not taken for another message.
    assert_eq!(assembly.take(&datagrams[3], now, TIMING), Ok(None));
    assert_eq!((assembly.partial(), assembly.held()), (0, 0));
}

#[test]
fn a_message_that_lost_fragments_completes_with_its_parity_in_any_order() {
    let mut assembly = Assembly::new(LIMITS);
    let (message, datagrams) = cut(0, 4_500, 2);

    // Five of data, two of parity: two lost, the rest backwards.
    let arriving = [6, 5, 4, 1, 0].map(|index| datagrams[index].clone());

    assert_eq!(take_all(&mut assembly, arriving, Instant::now()), [message]);
}

#[test]
fn a_fragment_that_arrives_twice_counts_once() {
    let mut assembly = Assembly::new(LIMITS);
    let (message, datagrams) = cut(0, 2_500, 1);
    let now = Instant::now();

    assert_eq!(assembly.take(&datagrams[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[3], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&datagrams[2], now, TIMING), Ok(Some(message)));
}

/// What `assembly` asks for at `now`, as the messages and places.
fn asked(assembly: &mut Assembly, now: Instant) -> Vec<(u32, Vec<u16>)> {
    let requests = assembly.tick(now, TIMING);
    requests
        .into_iter()
        .map(|request| (request.message, request.places))
        .collect()
}

#[test]
fn a_message_short_of_fragments_is_asked_for_once_a_later_one_arrives() {
    let mut assembly = Assembly::new(LIMITS);
    let (message, first) = cut(0, 2_500, 0);
    let (_, second) = cut(1, 500, 0);
    let start = Instant::now();
    assembly.take(&first[0], start, TIMING).unwrap();
    assembly.take(&first[1], start, TIMING).unwrap();

    let later = start + Duration::from_millis(5);
    assembly.take(&second[0], later, TIMING).unwrap();

    // The path is given a moment to deliver what it reordered.
    assert_eq!(asked(&mut assembly, later + TIMING.reorder / 2), []);
    assert_eq!(asked(&mut assembly, later + TIMING.reorder), [(0, vec![2])]);
    // What is sent again completes it.
    let repaired = later + TIMING.reorder * 2;
    assert_eq!(
        assembly.take(&first[2], repaired, TIMING),
        Ok(Some(message))
    );
}

#[test]
fn a_message_whose_last_fragment_came_short_is_asked_for() {
    let mut assembly = Assembly::new(LIMITS);
    let (_, datagrams) = cut(0, 2_500, 1);
    let now = Instant::now();

    // Four fragments, three needed: the first two lost.
    assembly.take(&datagrams[2], now, TIMING).unwrap();
    assembly.take(&datagrams[3], now, TIMING).unwrap();

    assert_eq!(asked(&mut assembly, now + TIMING.reorder), [(0, vec![0])]);
}

#[test]
fn a_message_nothing_more_of_which_comes_is_asked_for_after_a_round_trip() {
    let mut assembly = Assembly::new(LIMITS);
    let (_, datagrams) = cut(0, 2_500, 0);
    let start = Instant::now();
    assembly.take(&datagrams[0], start, TIMING).unwrap();
    let last = start + TIMING.retry / 2;
    assembly.take(&datagrams[1], last, TIMING).unwrap();

    assert_eq!(asked(&mut assembly, start + TIMING.retry), []);
    assert_eq!(assembly.next_deadline(), Some(last + TIMING.retry));
    assert_eq!(asked(&mut assembly, last + TIMING.retry), [(0, vec![2])]);
}

#[test]
fn a_message_that_goes_on_arriving_after_a_pause_is_not_given_up() {
    let start = Instant::now();
    let mut assembly = Assembly::new(LIMITS);
    let (message, datagrams) = cut(0, 20 * ROOM, 0);
    assembly.take(&datagrams[0], start, TIMING).unwrap();

    // Nothing comes for as long as a repair takes, and it is asked for.
    let mut now = start + TIMING.retry;
    assert_eq!(asked(&mut assembly, now).len(), 1);

    // Then the rest of it comes, over longer than all the requests for a
    // message that does not come take.
    let (last, rest) = datagrams[1..].split_last().unwrap();
    for datagram in rest {
        now += TIMING.retry / 2;
        assert_eq!(asked(&mut assembly, now), []);
        assert_eq!(assembly.take(datagram, now, TIMING), Ok(None));
    }
    assert!(now > start + TIMING.retry * (u32::from(MOST_REQUESTS) + 2));
    assert_eq!(assembly.take(last, now, TIMING), Ok(Some(message)));
}

#[test]
fn a_message_held_up_more_often_than_it_may_be_asked_for_is_not_given_up() {
    let mut now = Instant::now();
    let mut assembly = Assembly::new(LIMITS);
    let pauses = usize::from(MOST_REQUESTS) + 3;
    let (message, datagrams) = cut(0, (pauses + 1) * ROOM, 0);

    let (last, rest) = datagrams.split_last().unwrap();
    for datagram in rest {
        assert_eq!(assembly.take(datagram, now, TIMING), Ok(None));
        now += TIMING.retry;
        assert_eq!(asked(&mut assembly, now).len(), 1);
    }
    assert_eq!(assembly.take(last, now, TIMING), Ok(Some(message)));
}

#[test]
fn a_fragment_that_comes_again_says_that_its_message_is_still_being_sent() {
    let start = Instant::now();
    let mut assembly = Assembly::new(LIMITS);
    let (_, datagrams) = cut(0, 3 * ROOM, 0);
    assembly.take(&datagrams[0], start, TIMING).unwrap();

    let again = start + TIMING.retry / 2;
    assembly.take(&datagrams[0], again, TIMING).unwrap();

    assert_eq!(asked(&mut assembly, start + TIMING.retry), []);
    assert_eq!(asked(&mut assembly, again + TIMING.retry).len(), 1);
}

#[test]
fn a_message_asked_for_after_a_pause_has_the_time_of_a_repair_when_a_later_one_arrives() {
    let start = Instant::now();
    let mut assembly = Assembly::new(LIMITS);
    let (_, first) = cut(0, 3 * ROOM, 0);
    let (_, second) = cut(1, 3 * ROOM, 0);
    assembly.take(&first[0], start, TIMING).unwrap();
    let paused = start + TIMING.retry;
    assert_eq!(asked(&mut assembly, paused), [(0, vec![1, 2])]);

    let later = paused + TIMING.reorder / 2;
    assembly.take(&second[0], later, TIMING).unwrap();

    // What was asked for is on its way: asked for again only once it is
    // late.
    assert_eq!(asked(&mut assembly, later + TIMING.reorder), []);
    let late = asked(&mut assembly, paused + TIMING.retry);
    assert_eq!(late, [(0, vec![1, 2])]);
}

#[test]
fn a_message_is_asked_for_again_for_more_and_then_given_up_and_freed() {
    let mut assembly = Assembly::new(LIMITS);
    let (_, datagrams) = cut(0, 3_500, 1);
    let start = Instant::now();
    assembly.take(&datagrams[0], start, TIMING).unwrap();
    let at = |retries: u32| start + TIMING.retry * retries;

    assert_eq!(asked(&mut assembly, at(1)), [(0, vec![1, 2, 3])]);
    assert_eq!(asked(&mut assembly, at(2)), [(0, vec![1, 2, 3, 4])]);
    assert_eq!(MOST_REQUESTS, 5);
    for retries in 3..=5 {
        assert_eq!(asked(&mut assembly, at(retries)), [(0, vec![1, 2, 3, 4])]);
    }
    assert_eq!(asked(&mut assembly, at(6)), []);
    assert_eq!((assembly.partial(), assembly.held()), (0, 0));
    assert_eq!(assembly.next_deadline(), None);

    // What arrives of it later starts nothing anew.
    assembly.take(&datagrams[1], at(7), TIMING).unwrap();
    assert_eq!(assembly.partial(), 0);
}

#[test]
fn a_message_of_which_nothing_came_is_asked_for_whole_by_its_number() {
    let mut assembly = Assembly::new(LIMITS);
    let (_, first) = cut(0, 500, 0);
    let (_, third) = cut(2, 500, 0);
    let now = Instant::now();

    take_all(&mut assembly, first, now);
    take_all(&mut assembly, third, now);

    assert_eq!(asked(&mut assembly, now + TIMING.reorder), [(1, vec![])]);
}

#[test]
fn messages_complete_in_the_order_their_last_fragment_arrives() {
    let mut assembly = Assembly::new(LIMITS);
    let (first, first_datagrams) = cut(0, 2_000, 0);
    let (second, second_datagrams) = cut(1, 500, 0);

    let arriving = [
        first_datagrams[0].clone(),
        second_datagrams[0].clone(),
        first_datagrams[1].clone(),
    ];

    assert_eq!(
        take_all(&mut assembly, arriving, Instant::now()),
        [second, first]
    );
}

#[test]
fn no_more_messages_are_put_together_at_once_than_the_most() {
    let mut assembly = Assembly::new(LIMITS);
    let now = Instant::now();

    // Each loses its second fragment of two.
    for number in 0..u32::try_from(2 * MOST_PARTIAL).unwrap() {
        let (_, datagrams) = cut(number, 2_000, 0);
        assembly.take(&datagrams[0], now, TIMING).unwrap();
        assert!(assembly.partial() <= MOST_PARTIAL);
    }

    assert_eq!(assembly.partial(), MOST_PARTIAL);
    // The oldest went first: the newest can still complete.
    let newest = u32::try_from(2 * MOST_PARTIAL - 1).unwrap();
    let (message, datagrams) = cut(newest, 2_000, 0);
    assert_eq!(assembly.take(&datagrams[1], now, TIMING), Ok(Some(message)));
    let (_, oldest) = cut(0, 2_000, 0);
    assert_eq!(assembly.take(&oldest[1], now, TIMING), Ok(None));
}

#[test]
fn what_is_held_for_messages_that_do_not_complete_is_bounded_by_the_limit() {
    let limits = ReceiveLimits {
        unreliable: 10_000,
        ..LIMITS
    };
    let mut assembly = Assembly::new(limits);
    let now = Instant::now();

    // Messages as large as the limit, each short of one fragment.
    for number in 0..20 {
        let (_, datagrams) = cut(number, 10_000, 0);
        let all_but_one = datagrams[..datagrams.len() - 1].to_vec();
        assert_eq!(
            take_all(&mut assembly, all_but_one, now),
            Vec::<Vec<u8>>::new()
        );
        assert!(
            assembly.held() <= 2 * limits.unreliable,
            "{}",
            assembly.held()
        );
    }
}

#[test]
fn a_message_over_the_limit_is_a_violation() {
    let limits = ReceiveLimits {
        unreliable: 2_000,
        ..LIMITS
    };
    let mut assembly = Assembly::new(limits);
    let (_, within) = cut(0, 2_000, 0);
    let (_, over) = cut(1, 2_001, 0);
    let now = Instant::now();

    assert_eq!(assembly.take(&within[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&over[0], now, TIMING), Err(OVERSIZED));
}

#[test]
fn a_side_that_accepts_no_unreliable_message_takes_no_fragment() {
    let limits = ReceiveLimits {
        unreliable: 0,
        ..LIMITS
    };
    let mut assembly = Assembly::new(limits);
    let (_, empty) = cut(0, 0, 0);

    assert_eq!(
        assembly.take(&empty[0], Instant::now(), TIMING),
        Err(OVERSIZED)
    );
}

#[test]
fn a_datagram_that_is_no_fragment_is_a_violation() {
    let mut assembly = Assembly::new(LIMITS);
    let now = Instant::now();
    let (_, datagrams) = cut(0, 2_000, 0);

    let short = datagrams[0].slice(..10);
    assert_eq!(assembly.take(&short, now, TIMING), Err(MALFORMED));
    // A payload of an odd size.
    let odd = datagrams[0].slice(..datagrams[0].len() - 1);
    assert_eq!(assembly.take(&odd, now, TIMING), Err(MALFORMED));
}

#[test]
fn fragments_of_one_message_that_disagree_are_a_violation() {
    let mut assembly = Assembly::new(LIMITS);
    let now = Instant::now();
    let (_, one_shape) = cut(0, 2_000, 0);
    let (_, another) = cut(0, 3_000, 0);

    assert_eq!(assembly.take(&one_shape[0], now, TIMING), Ok(None));
    assert_eq!(assembly.take(&another[1], now, TIMING), Err(DISAGREEING));
}

#[test]
fn numbers_go_on_from_zero_after_the_largest() {
    let mut assembly = Assembly::new(LIMITS);
    let now = Instant::now();
    let (last, last_datagrams) = cut(u32::MAX, 500, 0);
    let (first, first_datagrams) = cut(0, 500, 0);

    assert_eq!(take_all(&mut assembly, last_datagrams, now), [last]);
    assert_eq!(take_all(&mut assembly, first_datagrams, now), [first]);
}

#[test]
fn what_arrives_of_a_message_long_done_is_ignored() {
    let mut assembly = Assembly::new(LIMITS);
    let now = Instant::now();
    let far_ahead = u32::try_from(REMEMBERED).unwrap() + 1;
    let (_, newest) = cut(far_ahead, 500, 0);
    take_all(&mut assembly, newest, now);

    let waiting = assembly.partial();
    let (_, ancient) = cut(0, 2_000, 0);
    assert_eq!(assembly.take(&ancient[0], now, TIMING), Ok(None));
    assert_eq!(assembly.partial(), waiting);
}

#[test]
fn a_message_comes_with_the_room_after_it_that_the_limits_ask_for() {
    let limits = ReceiveLimits {
        tailroom: 64,
        ..LIMITS
    };
    let mut assembly = Assembly::new(limits);
    let (message, datagrams) = cut(0, 2_500, 1);

    let arriving = [0, 1, 3].map(|index| datagrams[index].clone());
    let completed = take_all(&mut assembly, arriving, Instant::now());

    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0], message);
    assert!(completed[0].capacity() >= message.len() + 64);
}
