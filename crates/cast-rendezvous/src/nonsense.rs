//! Bytes and messages that no program of ours would send. Anybody can send
//! them to the server, and a server that is not to be trusted to a host and
//! a client. Whatever comes, it is read or refused, and nothing is left of
//! it.

use std::time::Duration;

use cast_identity::Fingerprint;
use tokio::io::{AsyncWriteExt, duplex};
use tokio::time::timeout;

use crate::address::ServerAddress;
use crate::line::{CHUNK, Line, LineError};
use crate::message::{LENGTH_LEN, MOST_LEN, Message};
use crate::name::ShortName;
use crate::reach::runtime;
use crate::relay::{KEY_LEN, Pass, SEALED_LEN};

/// How many of each kind are made up.
pub(crate) const EACH: usize = 20_000;

/// Longer than anything here takes.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);

/// Numbers that look random and are the same each time (`SplitMix64`).
pub(crate) struct Numbers(pub(crate) u64);

impl Numbers {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    pub(crate) fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(end).unwrap()).unwrap()
    }

    /// A byte, which is often one of the ends of what a field holds.
    fn byte(&mut self) -> u8 {
        let [which, byte, ..] = self.next().to_le_bytes();
        let ends = [0x00, 0xFF, 0x80, 0x01];
        ends.get(usize::from(which % 16)).copied().unwrap_or(byte)
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.byte()).collect()
    }

    /// One of a few machines, so that they meet.
    pub(crate) fn machine(&mut self) -> Fingerprint {
        Fingerprint::from([u8::try_from(self.below(4)).unwrap(); 32])
    }

    /// Any message, about one of a few visits.
    pub(crate) fn message(&mut self) -> Message {
        let visit = u32::try_from(self.below(4)).unwrap();
        match self.below(17) {
            0 => Message::Here,
            1 => Message::Beat,
            2 => Message::Ask(self.machine()),
            3 => Message::Asked(visit, self.machine()),
            4 => Message::Answer(visit),
            5 => {
                let len = 1 + self.below(MOST_LEN - 5);
                Message::Words(visit, self.bytes(len))
            }
            6 => Message::Over(visit),
            7 => Message::Relay(visit, self.pass()),
            8 => Message::Enter(self.pass().sealed),
            9 => Message::Ready,
            10 => Message::Closed,
            11 => Message::Invite,
            12 => Message::Invited(self.name()),
            13 => Message::Uninvite,
            14 => Message::AskByName(self.name()),
            15 => Message::AskedByName(visit, self.machine()),
            _ => Message::NotThere,
        }
    }

    /// One of a few names.
    fn name(&mut self) -> ShortName {
        ShortName::from_number(u32::try_from(self.below(4)).unwrap()).unwrap()
    }

    /// A pass that no server gave.
    fn pass(&mut self) -> Pass {
        Pass {
            kilobits: u32::from(self.byte()),
            key: self.bytes(KEY_LEN).try_into().unwrap(),
            sealed: self.bytes(SEALED_LEN).try_into().unwrap(),
        }
    }

    /// Changes some of `bytes`.
    pub(crate) fn mangle(&mut self, bytes: &mut [u8]) {
        for _ in 0..=self.below(4) {
            let at = self.below(bytes.len());
            bytes[at] = self.byte();
        }
    }
}

/// Reads `body`. Whatever is made of it has to be written as it came.
fn is_read(body: &[u8]) -> bool {
    let Ok(message) = Message::read(body) else {
        return false;
    };
    assert_eq!(&message.written()[LENGTH_LEN..], body);
    true
}

#[test]
fn bytes_that_are_no_message_are_read_or_refused() {
    let mut numbers = Numbers(1);
    let mut were_read = 0;
    for _ in 0..EACH {
        let mut mangled = numbers.message().written().split_off(LENGTH_LEN);
        numbers.mangle(&mut mangled);
        were_read += usize::from(is_read(&mangled));
        mangled.truncate(numbers.below(mangled.len() + 1));
        is_read(&mangled);

        let len = numbers.below(60);
        let mut made_up = numbers.bytes(len);
        is_read(&made_up);
        // One of the kinds there are, so that what follows is looked at.
        if let Some(kind) = made_up.first_mut() {
            *kind %= 18;
            were_read += usize::from(is_read(&made_up));
        }
    }
    assert!(were_read > EACH / 10, "only {were_read} were messages");
}

#[test]
fn what_arrives_in_pieces_is_what_was_sent_up_to_what_is_no_message() {
    let mut numbers = Numbers(2);
    runtime().unwrap().block_on(async {
        for _ in 0..EACH / 10 {
            let mut sent = Vec::new();
            for _ in 0..numbers.below(12) {
                let mut message = numbers.message().written();
                if numbers.below(8) == 0 {
                    numbers.mangle(&mut message);
                }
                sent.extend(message);
            }
            let (mut from, to) = duplex(1 + numbers.below(2 * CHUNK));
            let pieces: Vec<Vec<u8>> = sent
                .chunks(1 + numbers.below(2_000))
                .map(<[u8]>::to_vec)
                .collect();
            let sending = async move {
                for piece in pieces {
                    // It is hung up on at what is no message.
                    if from.write_all(&piece).await.is_err() {
                        return;
                    }
                }
            };
            let reading = async {
                let mut line = Line::over(to);
                let mut came = Vec::new();
                loop {
                    match line.next().await {
                        Ok(message) => came.extend(message.written()),
                        Err(error) => return (came, error),
                    }
                    assert!(line.waiting() <= MOST_LEN + CHUNK);
                }
            };
            let both = async { tokio::join!(sending, reading) };
            let ((), (came, ended)) = timeout(PATIENCE, both).await.expect("it hangs");

            assert!(sent.starts_with(&came));
            match ended {
                LineError::Malformed(_) => {}
                // Less than a message may be left.
                LineError::Ended => assert!(sent.len() - came.len() < LENGTH_LEN + MOST_LEN),
                other => panic!("{other}"),
            }
        }
    });
}

#[test]
fn text_that_is_no_address_is_read_or_refused() {
    let mut numbers = Numbers(3);
    let fingerprint = "ab".repeat(32);
    let addresses = ["find.example:443", "192.0.2.1:8443", "[2001:db8::1]:443"];
    let mut were_read = 0;
    for _ in 0..EACH {
        let text = format!("{}/{fingerprint}", addresses[numbers.below(3)]);
        let mut text: Vec<char> = text.chars().collect();
        for _ in 0..=numbers.below(3) {
            let at = numbers.below(text.len().min(24));
            let other = ['[', ']', ':', '/', '0', '\0', ' ', 'ñ', '🦀'][numbers.below(9)];
            match numbers.below(3) {
                0 => text[at] = other,
                1 => text.insert(at, other),
                _ => drop(text.remove(at)),
            }
        }
        let text: String = text.into_iter().collect();
        if let Ok(address) = text.parse::<ServerAddress>() {
            were_read += 1;
            assert_eq!(address.to_string().parse(), Ok(address), "{text}");
        }
    }
    assert!(were_read > EACH / 100, "only {were_read} were addresses");
}
