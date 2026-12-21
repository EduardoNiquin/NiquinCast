//! End-to-end checks of a client whose frames arrive out of order: one that
//! arrives before a frame it depends on waits for it a little, instead of
//! costing a keyframe.
//!
//! The tests say when each frame arrived instead of waiting for time to
//! pass, so that what they check does not depend on how fast the machine
//! runs.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::time::{Duration, Instant};

use cast_frame::Codec;

use crate::common::{Arrived, NotingClient, PATIENCE, before_now, eventually, video_frame};

const KEY: bool = true;
const DELTA: bool = false;

/// Longer ago than a frame waits for those before it.
const LONG_AGO: Duration = Duration::from_secs(1);

/// More frames than a client lets wait for one before them.
const TOO_MANY: u64 = 129;

/// The frame numbered `sequence` of an H.264 stream, captured 20 ms after
/// the one before it, which arrived at `arrived`.
fn frame(sequence: u64, keyframe: bool, arrived: Instant) -> Arrived {
    let pts = Duration::from_millis(20 * sequence);
    video_frame(Codec::H264, sequence, keyframe, pts, arrived)
}

/// A moment so far ahead that a frame said to arrive then waits for those
/// before it for as long as any test runs.
fn far_ahead() -> Instant {
    Instant::now() + PATIENCE
}

#[test]
fn a_frame_that_arrives_before_the_one_it_depends_on_waits_for_it() {
    let client = NotingClient::greeted(Codec::H264);

    let now = Instant::now();
    let early = far_ahead();
    client.host.hand(vec![
        frame(0, KEY, now),
        frame(2, DELTA, early),
        frame(3, DELTA, early),
    ]);
    assert!(eventually(|| client.decoded() == [0]));
    client.host.hand(vec![frame(1, DELTA, Instant::now())]);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [0, 20, 40, 60]);
    assert_eq!(summary.frames_lost, 0);
    assert_eq!(said, []);
}

#[test]
fn a_frame_waits_for_the_ones_before_it_only_so_long_and_then_a_keyframe_is_asked_for() {
    let mut client = NotingClient::greeted(Codec::H264);

    // Frame 1 never comes, and the frames after it have waited long.
    let long_ago = before_now(LONG_AGO);
    let now = Instant::now();
    client.host.hand(vec![
        frame(0, KEY, now),
        frame(2, DELTA, long_ago),
        frame(3, DELTA, long_ago),
    ]);
    client.asks_for_a_keyframe();
    client.host.hand(vec![frame(4, KEY, Instant::now())]);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [0, 80]);
    // The one that never came, and the two that were of no use without it.
    assert_eq!(summary.frames_lost, 3);
    assert_eq!(said, []);
}

#[test]
fn a_keyframe_ends_the_wait_of_the_frames_before_it_without_asking_for_another() {
    let client = NotingClient::greeted(Codec::H264);

    let now = Instant::now();
    client.host.hand(vec![
        frame(0, KEY, now),
        frame(2, DELTA, far_ahead()),
        frame(4, KEY, now),
        frame(5, DELTA, now),
    ]);
    // Without waiting for the end of the stream, when every frame goes on.
    assert!(eventually(|| client.decoded() == [0, 80, 100]));

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [0, 80, 100]);
    // Frames 1 and 3 never came, and frame 2 was of no use without frame 1.
    assert_eq!(summary.frames_lost, 3);
    assert_eq!(said, []);
}

#[test]
fn no_more_frames_wait_than_a_client_lets_wait() {
    let mut client = NotingClient::greeted(Codec::H264);

    // Frame 1 never comes. The frames after it would wait for as long as
    // the test runs, but there are too many of them.
    let early = far_ahead();
    let mut stream = vec![frame(0, KEY, Instant::now())];
    stream.extend((2..2 + TOO_MANY).map(|sequence| frame(sequence, DELTA, early)));
    client.host.hand(stream);
    client.asks_for_a_keyframe();

    let (summary, decoded, _) = client.closed();
    assert_eq!(decoded, [0]);
    assert_eq!(summary.frames_lost, 1 + TOO_MANY);
}

#[test]
fn frames_that_waited_for_one_before_them_are_not_taken_for_a_client_that_fell_behind() {
    let client = NotingClient::greeted(Codec::H264);
    client.host.hand(vec![frame(0, KEY, Instant::now())]);
    assert!(eventually(|| client.decoded() == [0]));

    // 160 ms of the stream that arrived long ago, and the frame they all
    // depend on, which arrives now. They waited for it, not for the
    // decoder: they go on as if they had arrived with it.
    let long_ago = before_now(LONG_AGO);
    let mut stream: Vec<_> = (2..10)
        .map(|sequence| frame(sequence, DELTA, long_ago))
        .collect();
    stream.push(frame(1, DELTA, Instant::now()));
    client.host.hand(stream);

    let (summary, decoded, said) = client.closed();
    let every_frame: Vec<u128> = (0..10).map(|sequence| 20 * sequence).collect();
    assert_eq!(decoded, every_frame);
    assert_eq!(summary.frames_lost, 0);
    assert_eq!(said, []);
}

#[test]
fn a_frame_that_arrives_after_the_wait_for_it_was_given_up_is_of_no_use() {
    let mut client = NotingClient::greeted(Codec::H264);
    let long_ago = before_now(LONG_AGO);
    client.host.hand(vec![
        frame(0, KEY, Instant::now()),
        frame(2, DELTA, long_ago),
    ]);
    client.asks_for_a_keyframe();

    client.host.hand(vec![frame(1, DELTA, Instant::now())]);

    let (summary, decoded, said) = client.closed();
    assert_eq!(decoded, [0]);
    // Frame 1 counted as lost when the wait for it was given up, and
    // frame 2 for want of it; frame 1 is not counted again when it comes.
    assert_eq!(summary.frames_lost, 2);
    assert_eq!(said, []);
}
