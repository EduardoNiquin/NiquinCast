//! Bytes that no program of ours would send. Whoever reaches a host can send
//! it any, and a panic while they are read would end it for everybody.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::time::Duration;

use cast_frame::{
    Button, Codec, EncodedFrame, EncodedSound, Input, Key, Motion, Pad, PadSlot, Place,
    PointerShape, Rumble, Size, Switch, Wheel,
};
use cast_proto::{
    HostPointer, Message, PROTOCOL_VERSION, Pairing, Refusal, SoundPacket, VideoPacket, Window,
};

/// How many messages of each kind are made up.
const EACH: usize = 20_000;

/// Numbers that look random and are the same each time (`SplitMix64`).
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(end).unwrap()).unwrap()
    }

    fn byte(&mut self) -> u8 {
        self.next().to_le_bytes()[0]
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.byte()).collect()
    }
}

/// Reads `bytes`. Whatever is made of them has to be a message like any
/// other, which travels and arrives as itself.
fn read(bytes: Vec<u8>) -> bool {
    let Ok(message) = Message::decode(bytes) else {
        return false;
    };
    assert_eq!(Message::decode(message.encode()).as_ref(), Ok(&message));
    true
}

/// One of every kind, as they are sent.
fn messages() -> Vec<Vec<u8>> {
    let time = Duration::from_millis(20);
    let sound = |number| EncodedSound {
        number,
        pts: time,
        data: vec![7; 40].into(),
    };
    let button = Switch::Button(Button::Back);
    let pixels = vec![0xFF; 4 * 3 * 2];
    let shape = PointerShape::new(Size::new(3, 2), (1, 1), pixels).unwrap();
    let place = Place { x: 1, y: 2 };
    let slot = PadSlot::ALL[1];
    let inputs = [
        Input::Pointer(place),
        Input::Motion(Motion { right: -1, down: 2 }),
        Input::Wheel(Wheel { right: -1, down: 2 }),
        Input::Down(button),
        Input::Up(Switch::Key(Key(4))),
        Input::Pad(slot, Some(Pad::default())),
        Input::Pad(slot, None),
        Input::LetGo,
        Input::NextDisplay,
    ];
    let pointers = [
        HostPointer::Unseen,
        HostPointer::Looks { number: 1 },
        HostPointer::LooksNew { number: 1, shape },
        HostPointer::At(place),
        HostPointer::Following,
        HostPointer::Held,
    ];
    let others = [
        Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: vec![Codec::Hevc, Codec::Raw],
            window: Some(Window {
                number: 7,
                age: time,
            }),
        },
        Message::Video(VideoPacket {
            sequence: 9,
            independent_from: 3,
            sent: time,
            frame: EncodedFrame {
                codec: Codec::H264,
                keyframe: true,
                pts: time,
                data: vec![5; 40].into(),
            },
        }),
        Message::Sound(SoundPacket {
            sound: sound(8),
            before: Some(sound(7)),
        }),
        Message::KeyframeRequest,
        Message::Missing { since: 3 },
        Message::Ping { asked: time },
        Message::Pong {
            asked: time,
            heard: time,
            answered: time,
        },
        Message::DecodeRate { most: None },
        Message::Control { allowed: true },
        Message::Rumble(slot, Rumble::default()),
        Message::Refused(Refusal::Unpaired),
        Message::Pairing(Pairing::Share([1; 33])),
        Message::Pairing(Pairing::Proof([1; 32])),
        Message::Pairing(Pairing::FoundThrough(Some("find.example:443".to_owned()))),
    ];
    let inputs = inputs.map(Message::Input);
    let pointers = pointers.map(Message::HostPointer);
    let all = others.iter().chain(&inputs).chain(&pointers);
    all.map(Message::encode).collect()
}

#[test]
fn a_message_that_is_cut_or_goes_on_too_long_is_read_or_refused() {
    let mut numbers = Numbers(1);
    for message in messages() {
        assert!(read(message.clone()), "{message:?} is no message");
        for len in 0..message.len() {
            read(message[..len].to_vec());
        }
        for more in 1..100 {
            read([message.clone(), numbers.bytes(more)].concat());
        }
    }
}

#[test]
fn a_message_with_bytes_that_are_wrong_is_read_or_refused() {
    let mut numbers = Numbers(2);
    for message in messages() {
        for _ in 0..EACH {
            let mut message = message.clone();
            for _ in 0..=numbers.below(4) {
                let at = numbers.below(message.len());
                // The ends of what a field holds are where it goes wrong.
                message[at] = match numbers.below(4) {
                    0 => 0x00,
                    1 => 0xFF,
                    2 => 0x80,
                    _ => numbers.byte(),
                };
            }
            read(message);
        }
    }
}

#[test]
fn bytes_that_were_never_a_message_are_read_or_refused() {
    let mut numbers = Numbers(3);
    let mut were_read = 0;
    for tag in 0..=u8::MAX {
        for _ in 0..EACH / 10 {
            let len = numbers.below(80);
            let bytes = numbers.bytes(len);
            were_read += usize::from(read([&[tag], &bytes[..]].concat()));
        }
    }
    // Some are messages by chance: what they hold was looked at.
    assert!(were_read > 100, "only {were_read} got past the first look");
}
