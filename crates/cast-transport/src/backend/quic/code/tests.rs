use super::*;

/// Bytes that differ along the message, so that a piece put in the wrong
/// place is noticed.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index * 7 + index / 251).to_le_bytes()[0])
        .collect()
}

/// The payloads of `datagrams` with their places, but for those at the
/// places `lost`.
fn arrived(datagrams: &[Bytes], lost: impl Fn(usize) -> bool) -> Vec<(usize, Bytes)> {
    datagrams
        .iter()
        .enumerate()
        .filter(|(index, _)| !lost(*index))
        .map(|(index, datagram)| (index, datagram.slice(HEADER_LEN..)))
        .collect()
}

/// Rebuilds a message of `shape` from the first that arrived of
/// `datagrams`, as many as it has data fragments.
fn rebuilt(shape: Shape, datagrams: &[Bytes], lost: impl Fn(usize) -> bool) -> Option<Vec<u8>> {
    let mut fragments = arrived(datagrams, lost);
    fragments.truncate(shape.data);
    rebuild(shape, &fragments, 0)
}

/// Losses of `share` of the packets, which fall apart.
fn apart(share: f64) -> Losses {
    Losses { share, run: 1.0 }
}

/// Losses of `share` of the packets, in runs of `run`.
fn in_runs(share: f64, run: f64) -> Losses {
    Losses { share, run }
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= expected * 1e-6
}

#[test]
fn the_chance_of_losing_a_message_is_that_of_losing_more_fragments_than_its_parity() {
    // Worked out apart, with exact binomial sums.
    assert!(close(failure(5, 1, 1, 0.02), 0.003_842_387_2));
    assert!(close(failure(6, 2, 1, 0.02), 0.000_152_914_56));
    assert!(close(failure(109, 9, 1, 0.02), 7.205_946_908e-5));
    assert!(close(failure(6, 1, 1, 0.002), 5.968_071_923e-5));
    assert!(close(failure(1, 0, 1, 0.5), 0.5));
    // Below the number expected to be lost, as good as certain.
    assert!(failure(101, 1, 1, 0.02) >= 0.5);
}

#[test]
fn a_message_gets_the_least_parity_that_leaves_one_in_a_hundred_short_or_as_much_as_its_data() {
    let parity = |loss, sizes: &[usize]| -> Vec<usize> {
        sizes
            .iter()
            .map(|&data| parity_for(data, apart(loss)))
            .collect()
    };
    let sizes = [1, 2, 4, 8, 20, 100, 600];

    // Worked out apart, from the same sums.
    assert_eq!(parity(0.002, &sizes), [0, 0, 0, 1, 1, 2, 4]);
    // One datagram lost one time in a hundred is on the edge, and rounds up.
    assert_eq!(parity(0.01, &sizes), [1, 1, 1, 1, 2, 4, 12]);
    assert_eq!(parity(0.02, &sizes), [1, 1, 1, 2, 2, 6, 21]);
    assert_eq!(parity(0.05, &sizes), [1, 1, 2, 3, 4, 11, 46]);
}

#[test]
fn a_message_on_a_path_that_loses_in_runs_gets_parity_for_whole_runs() {
    let parity = |losses, sizes: &[usize]| -> Vec<usize> {
        sizes.iter().map(|&data| parity_for(data, losses)).collect()
    };
    let sizes = [1, 2, 4, 8, 20, 100, 600];

    // Worked out apart, from the same sums: a frame of 1080p is 7 to 14
    // fragments, and a run of five covered takes five. A message of fewer
    // fragments than a run cannot cover one, and gets the parity of losses
    // that fall apart.
    assert_eq!(parity(in_runs(0.02, 5.0), &sizes), [1, 1, 1, 5, 5, 15, 35]);
    assert_eq!(parity(in_runs(0.01, 2.0), &sizes), [1, 2, 2, 2, 2, 6, 16]);
    // On either side of the length of a run.
    assert_eq!(parity(in_runs(0.02, 5.0), &[3, 4, 5, 6]), [1, 1, 5, 5]);
    // Bursts so rare that fewer than one message in a hundred meets one.
    assert_eq!(parity(in_runs(0.002, 5.0), &[8]), [0]);
    // A run is a whole number of packets, the nearest.
    assert_eq!(
        parity(in_runs(0.02, 4.6), &sizes),
        parity(in_runs(0.02, 5.0), &sizes)
    );
    assert_eq!(
        parity(in_runs(0.02, 1.4), &sizes),
        parity(apart(0.02), &sizes)
    );
    assert_eq!(
        parity(in_runs(0.02, f64::NAN), &sizes),
        parity(apart(0.02), &sizes)
    );
}

#[test]
fn a_path_that_loses_nothing_gets_no_parity() {
    assert_eq!(parity_for(4, apart(0.0)), 0);
    assert_eq!(parity_for(4, apart(f64::NAN)), 0);
    assert_eq!(parity_for(0, apart(0.5)), 0);
    assert_eq!(parity_for(4, in_runs(0.0, 5.0)), 0);
}

#[test]
fn a_path_that_loses_most_of_its_packets_gets_no_more_parity_than_the_most() {
    assert_eq!(parity_for(1, apart(0.9)), MOST_PARITY_PER_DATA);
    assert_eq!(
        parity_for(10, apart(1.0)),
        parity_for(10, apart(LOSS_CEILING))
    );
    assert_eq!(parity_for(20, in_runs(0.5, 5.0)), 20);
    assert_eq!(
        parity_for(10, in_runs(0.5, 1e9)),
        parity_for(10, apart(0.5))
    );
}

#[test]
fn a_message_is_cut_into_fragments_as_equal_as_they_can_be() {
    let none = |_| 0;

    assert_eq!(
        Shape::cut(3_000, 1_200, none),
        Some(Shape {
            len: 3_000,
            data: 3,
            parity: 0,
            shard: 1_000
        })
    );
    // Shards of the code have an even size.
    let odd = Shape::cut(3_001, 1_201, none).unwrap();
    assert_eq!((odd.data, odd.shard), (3, 1_002));
    // One fragment for a message that fits, of at least two bytes.
    assert_eq!(Shape::cut(100, 1_200, none).unwrap().data, 1);
    let empty = Shape::cut(0, 1_200, none).unwrap();
    assert_eq!((empty.data, empty.shard), (1, 2));
}

#[test]
fn a_message_too_large_to_number_its_fragments_is_not_cut() {
    assert!(Shape::cut(MOST_FRAGMENTS * 2, 2, |_| 0).is_some());
    assert_eq!(Shape::cut(MOST_FRAGMENTS * 2 + 1, 2, |_| 0), None);
    assert_eq!(Shape::cut(100, 1, |_| 0), None);
}

#[test]
fn parity_is_kept_within_what_the_code_and_the_header_allow() {
    let shape = Shape::cut(60_000 * 2, 2, |data| data).unwrap();

    assert!(shape.data + shape.parity <= MOST_FRAGMENTS, "{shape:?}");
    assert!(ReedSolomonEncoder::supports(shape.data, shape.parity));
    assert_eq!(Shape::cut(1_000, 1_200, |_| 100).unwrap().parity, 1);
    assert_eq!(Shape::cut(5_000, 1_200, |_| 100).unwrap().parity, 5);
}

#[test]
fn every_shape_a_sender_cuts_is_one_a_receiver_takes() {
    for len in (0..5_000).chain([65_000, 1 << 20]) {
        for room in [2, 6, 100, 1_186, 1_438] {
            let Some(shape) = Shape::cut(len, room, |data| parity_for(data, apart(0.05))) else {
                continue;
            };
            for index in [0, shape.total() - 1] {
                let header = header(shape, index);
                assert_eq!(
                    Shape::of(header, shape.shard),
                    Some(shape),
                    "{len} in {room}"
                );
            }
        }
    }
}

/// The header of fragment `index` of a message of `shape`.
fn header(shape: Shape, index: usize) -> Header {
    Header {
        message: 7,
        len: u32::try_from(shape.len).unwrap(),
        data: u16::try_from(shape.data).unwrap(),
        parity: u16::try_from(shape.parity).unwrap(),
        index: u16::try_from(index).unwrap(),
    }
}

#[test]
fn a_fragment_of_a_shape_no_sender_makes_is_refused() {
    let sound = Shape {
        len: 2_500,
        data: 3,
        parity: 2,
        shard: 834,
    };
    assert!(Shape::of(header(sound, 4), sound.shard).is_some());

    let refused = |shape: Shape, index: usize, shard: usize| Shape::of(header(shape, index), shard);
    // A place past the last fragment.
    assert_eq!(refused(sound, 5, sound.shard), None);
    // A shard of an odd size, or of none.
    assert_eq!(refused(sound, 0, 835), None);
    assert_eq!(refused(Shape { shard: 0, ..sound }, 0, 0), None);
    // No data at all.
    assert_eq!(refused(Shape { data: 0, ..sound }, 0, sound.shard), None);
    // Fragments that hold far more, or less, than the message.
    assert_eq!(refused(sound, 0, 2_000), None);
    assert_eq!(refused(sound, 0, 800), None);
    // More parity than a receiver will work for.
    let lavish = Shape {
        len: 100,
        data: 1,
        parity: 4,
        shard: 100,
    };
    assert_eq!(refused(lavish, 0, 100), None);
}

#[test]
fn a_message_that_lost_no_more_fragments_than_its_parity_is_rebuilt() {
    let message = pattern(5_000);
    let shape = Shape::cut(message.len(), 1_200, |_| 2).unwrap();
    let datagrams = Encoder::default().fragments(3, &message, shape);
    assert_eq!((shape.data, shape.parity), (5, 2));
    assert_eq!(datagrams.len(), 7);

    // Every pair of the seven fragments, data or parity.
    for first in 0..7 {
        for second in first..7 {
            let restored = rebuilt(shape, &datagrams, |index| index == first || index == second);
            assert!(
                restored.as_deref() == Some(&message[..]),
                "lost {first} and {second}"
            );
        }
    }
}

#[test]
fn a_burst_as_long_as_the_parity_is_survived_anywhere_in_a_large_message() {
    // A keyframe of 4K, about the largest one measured.
    let message = pattern(761_000);
    let shape = Shape::cut(message.len(), 1_386, |data| parity_for(data, apart(0.02))).unwrap();
    let datagrams = Encoder::default().fragments(0, &message, shape);
    let burst = shape.parity;

    for start in [0, 1, shape.data - burst / 2, shape.total() - burst] {
        let restored = rebuilt(shape, &datagrams, |index| {
            (start..start + burst).contains(&index)
        });
        assert!(
            restored.as_deref() == Some(&message[..]),
            "a burst from {start}"
        );
    }
}

#[test]
fn every_datagram_says_which_message_it_belongs_to_and_where() {
    let message = pattern(2_500);
    let shape = Shape::cut(message.len(), 1_000, |_| 1).unwrap();

    let datagrams = Encoder::default().fragments(41, &message, shape);

    for (index, datagram) in datagrams.iter().enumerate() {
        let (header, payload) = Header::read(datagram).unwrap();
        assert_eq!(
            (header.message, header.len, header.data, header.parity),
            (41, 2_500, 3, 1)
        );
        assert_eq!(usize::from(header.index), index);
        assert_eq!(payload.len(), shape.shard);
    }
    // The data in order, the last one filled with zeros.
    assert_eq!(&datagrams[0][HEADER_LEN..], &message[..834]);
    assert_eq!(
        &datagrams[2][HEADER_LEN..HEADER_LEN + 832],
        &message[1_668..]
    );
    assert_eq!(&datagrams[2][HEADER_LEN + 832..], [0, 0]);
}

#[test]
fn the_parity_is_that_of_the_code_the_protocol_document_names() {
    // A fixed message and what this code makes of it: an implementation
    // that computes another code cannot talk to this one.
    let message: Vec<u8> = (0..12).collect();
    let shape = Shape::cut(message.len(), 4, |_| 2).unwrap();
    let datagrams = Encoder::default().fragments(0, &message, shape);
    let parity: Vec<&[u8]> = datagrams[3..]
        .iter()
        .map(|datagram| &datagram[HEADER_LEN..])
        .collect();

    assert_eq!((shape.data, shape.parity, shape.shard), (3, 2, 4));
    assert_eq!(parity, [&[19_u8, 188, 15, 11][..], &[31, 177, 1, 4][..]]);
}

#[test]
fn a_message_comes_with_the_room_after_it_that_is_asked_for() {
    let message = pattern(3_000);
    let shape = Shape::cut(message.len(), 1_200, |_| 1).unwrap();
    let datagrams = Encoder::default().fragments(0, &message, shape);

    for lost in [None, Some(0)] {
        let mut fragments = arrived(&datagrams, |index| Some(index) == lost);
        fragments.truncate(shape.data);
        let restored = rebuild(shape, &fragments, 64).unwrap();
        assert!(restored == message);
        assert!(restored.capacity() >= message.len() + 64);
    }
}

#[test]
fn an_empty_message_travels_in_one_datagram_and_arrives_empty() {
    let shape = Shape::cut(0, 1_200, |_| 1).unwrap();
    let datagrams = Encoder::default().fragments(0, &[], shape);

    assert_eq!(datagrams.len(), 2);
    let restored = rebuilt(shape, &datagrams, |index| index == 0);
    assert_eq!(restored, Some(Vec::new()));
}
