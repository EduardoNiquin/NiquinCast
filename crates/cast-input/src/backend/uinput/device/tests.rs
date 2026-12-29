//! A gamepad as a game finds it, which takes a kernel that lets this
//! program make one.

use std::path::PathBuf;
use std::sync::mpsc;

use cast_frame::{PadButton, PadButtons, Stick};
use evdev::{AbsoluteAxisCode, FFReplay, FFTrigger, KeyCode};

use super::*;

/// Longer than anything here takes: a test that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(5);

/// Opens `device` as a game does, and keeps what it tells from everybody
/// else: from the desktop, and from Steam, which would act on it.
fn opened_alone(device: &Device) -> (evdev::Device, PathBuf) {
    let nodes = now(&device.made).enumerate_dev_nodes_blocking().unwrap();
    let node = nodes.map(Result::unwrap).next().unwrap();
    let deadline = Instant::now() + PATIENCE;
    loop {
        // It is given to the user of the machine a moment after it is made.
        match evdev::Device::open(&node) {
            Ok(mut opened) => {
                opened.grab().unwrap();
                return (opened, node);
            }
            Err(error) => assert!(Instant::now() < deadline, "{}: {error}", node.display()),
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// What `game` is told next, as pairs of a code and a value.
fn told(game: &mut evdev::Device) -> Vec<(u16, i32)> {
    let mut ready = [PollFd::new(&*game, PollFlags::IN)];
    wait_for(&mut ready, Some(PATIENCE)).unwrap();
    assert!(!ready[0].revents().is_empty(), "the game was told nothing");
    game.fetch_events()
        .unwrap()
        .filter(|event| event.event_type() != evdev::EventType::SYNCHRONIZATION)
        .map(|event| (event.code(), event.value()))
        .collect()
}

#[test]
#[ignore = "plugs a gamepad into this machine for a moment, which its desktop and Steam notice"]
fn a_game_finds_a_pad_of_an_xbox_360_that_is_held_and_rumbles() {
    let (rumbles, felt) = mpsc::channel();
    let device = Device::plugged_in(move |rumble| {
        let _ = rumbles.send((rumble, Instant::now()));
    })
    .unwrap();
    let (mut game, node) = opened_alone(&device);

    // What games and the database of SDL know it by.
    let id = game.input_id();
    assert_eq!((id.vendor(), id.product()), (0x045E, 0x028E));
    assert_eq!(game.name(), Some("Microsoft X-Box 360 pad"));
    let ranges: Vec<_> = game
        .get_absinfo()
        .unwrap()
        .map(|(axis, range)| (axis, range.minimum(), range.maximum()))
        .collect();
    let (stick, trigger) = ((-32_768, 32_767), (0, 255));
    let expected = [
        (AbsoluteAxisCode::ABS_X, stick),
        (AbsoluteAxisCode::ABS_Y, stick),
        (AbsoluteAxisCode::ABS_Z, trigger),
        (AbsoluteAxisCode::ABS_RX, stick),
        (AbsoluteAxisCode::ABS_RY, stick),
        (AbsoluteAxisCode::ABS_RZ, trigger),
        (AbsoluteAxisCode::ABS_HAT0X, (-1, 1)),
        (AbsoluteAxisCode::ABS_HAT0Y, (-1, 1)),
    ];
    assert_eq!(ranges, expected.map(|(axis, (min, max))| (axis, min, max)));

    // Held, and let go of again: only what changes is told.
    let held = Pad {
        buttons: PadButtons::default()
            .with(PadButton::West, true)
            .with(PadButton::Up, true),
        left: Stick { x: i16::MIN, y: 1 },
        right_trigger: 255,
        ..Pad::default()
    };
    device.hold(held).unwrap();
    let west = KeyCode::BTN_NORTH.0;
    let down = [(west, 1), (0, -32_768), (1, 1), (5, 255), (0x11, -1)];
    assert_eq!(told(&mut game), down);
    device.hold(Pad::default()).unwrap();
    assert_eq!(told(&mut game), down.map(|(code, _)| (code, 0)));

    // A game waits in the kernel until its effect is taken.
    let rumble = Rumble {
        strong: 0x8000,
        weak: 0x1234,
    };
    let effect = FFEffectData {
        direction: 0,
        trigger: FFTrigger::default(),
        replay: FFReplay {
            length: 100,
            delay: 0,
        },
        kind: FFEffectKind::Rumble {
            strong_magnitude: rumble.strong,
            weak_magnitude: rumble.weak,
        },
    };
    let asked = Instant::now();
    let mut effect = game.upload_ff_effect(effect).unwrap();
    let answered = asked.elapsed();
    effect.play(1).unwrap();
    let (begun, begun_at) = felt.recv_timeout(PATIENCE).unwrap();
    let (ended, ended_at) = felt.recv_timeout(PATIENCE).unwrap();
    assert_eq!((begun, ended), (rumble, Rumble::default()));
    assert!(ended_at - begun_at >= Duration::from_millis(99));
    assert!(answered < Duration::from_secs(1), "took {answered:?}");
    // Erased as it is dropped, which waits for an answer too.
    drop(effect);

    drop(device);
    assert!(!node.exists(), "the gamepad is still there");
}
