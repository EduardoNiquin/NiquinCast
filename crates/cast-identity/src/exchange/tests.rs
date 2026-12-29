use std::fmt::Write;

use std::convert::Infallible;

use spake2::rand_core::{TryCryptoRng, TryRng};

use super::*;

fn code(text: &str) -> Code {
    text.parse().unwrap()
}

fn parties(client: u8, host: u8) -> Parties {
    Parties {
        client: Fingerprint::from([client; 32]),
        host: Fingerprint::from([host; 32]),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

/// Draws the same byte for ever.
struct Always(u8);

impl TryRng for Always {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        Ok(u32::from_le_bytes([self.0; 4]))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        Ok(u64::from_le_bytes([self.0; 8]))
    }

    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Infallible> {
        bytes.fill(self.0);
        Ok(())
    }
}

impl TryCryptoRng for Always {}

/// Runs the exchange between a client and a host that go by these codes and
/// parties. Whether the host lets the client in, and if it does whether the
/// client takes it for the one.
fn agree(client: (&str, Parties), host: (&str, Parties)) -> Option<bool> {
    let (exchange, share) = ClientExchange::begin(&code(client.0), &client.1);
    let (waiting, host_share) = HostExchange::answer(&code(host.0), &host.1, &share).unwrap();
    let (proof, awaited) = exchange.answer(&host_share).unwrap();
    waiting.check(&proof).map(|proof| awaited.is(&proof))
}

#[test]
fn what_is_exchanged_is_what_another_program_works_out() {
    let who = parties(testdata::CLIENT, testdata::HOST);
    let code = code(testdata::CODE);

    let random = Always(testdata::CLIENT_RANDOM);
    let (exchange, client_share) = ClientExchange::begin_with(&code, &who, random);
    let random = Always(testdata::HOST_RANDOM);
    let (waiting, host_share) =
        HostExchange::answer_with(&code, &who, &client_share, random).unwrap();
    let (client_proof, awaited) = exchange.answer(&host_share).unwrap();
    let host_proof = waiting.check(&client_proof).unwrap();

    assert_eq!(hex(&client_share), testdata::CLIENT_SHARE);
    assert_eq!(hex(&host_share), testdata::HOST_SHARE);
    assert_eq!(hex(&client_proof), testdata::CLIENT_PROOF);
    assert_eq!(hex(&host_proof), testdata::HOST_PROOF);
    assert!(awaited.is(&host_proof));
}

#[test]
fn two_sides_with_the_same_code_that_see_each_other_agree() {
    let who = parties(1, 2);

    assert_eq!(agree(("48217730", who), ("4821-7730", who)), Some(true));
}

#[test]
fn two_sides_with_another_code_or_another_view_of_who_they_are_do_not_agree() {
    const CODE: &str = "48217730";
    let who = parties(1, 2);

    assert_eq!(agree(("48217731", who), (CODE, who)), None);
    // Somebody between them proved an identity of their own to one or both.
    for (client_sees, host_sees) in [
        (parties(1, 3), who),
        (who, parties(3, 2)),
        (parties(1, 3), parties(3, 2)),
        (parties(2, 1), who),
    ] {
        assert_eq!(agree((CODE, client_sees), (CODE, host_sees)), None);
    }
}

#[test]
fn neither_side_takes_its_own_words_for_those_of_the_other() {
    let (who, code) = (parties(1, 2), code("48217730"));
    let (exchange, share) = ClientExchange::begin(&code, &who);
    let (waiting, host_share) = HostExchange::answer(&code, &who, &share).unwrap();

    let (reflected, _) = ClientExchange::begin(&code, &who);
    assert_eq!(reflected.answer(&share).unwrap_err(), InvalidShare);
    let turned = HostExchange::answer(&code, &who, &host_share);
    assert_eq!(turned.unwrap_err(), InvalidShare);

    let (proof, awaited) = exchange.answer(&host_share).unwrap();
    assert!(!awaited.is(&proof));
    let of_the_host = waiting.check(&proof).unwrap();
    assert!(waiting.check(&of_the_host).is_none());
}

#[test]
fn a_share_that_is_no_point_of_the_group_is_refused() {
    let point = |bytes: &str| {
        let bytes: Vec<u8> = (0..32)
            .map(|at| u8::from_str_radix(&bytes[2 * at..2 * at + 2], 16).unwrap())
            .collect();
        <[u8; 32]>::try_from(bytes).unwrap()
    };
    let bad = [
        // The neutral element, and the point of order two.
        point("0100000000000000000000000000000000000000000000000000000000000000"),
        point("ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f"),
        // A point of order eight.
        point("c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a"),
        // Not on the curve.
        point("0200000000000000000000000000000000000000000000000000000000000000"),
        // The neutral element once more, written another way.
        point("eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f"),
    ];
    let (who, code) = (parties(1, 2), code("48217730"));

    for point in bad {
        let share_of = |side: u8| -> Share { as_share(&[&[side], &point[..]].concat()) };

        let answered = HostExchange::answer(&code, &who, &share_of(b'A'));
        assert_eq!(answered.unwrap_err(), InvalidShare, "{}", hex(&point));

        let (exchange, _) = ClientExchange::begin(&code, &who);
        let answered = exchange.answer(&share_of(b'B'));
        assert_eq!(answered.unwrap_err(), InvalidShare, "{}", hex(&point));
    }
}

#[test]
fn every_exchange_over_a_code_is_another() {
    let (who, code) = (parties(1, 2), code("48217730"));

    let (_, first) = ClientExchange::begin(&code, &who);
    let (_, second) = ClientExchange::begin(&code, &who);

    assert_ne!(first, second);
}

#[test]
fn debug_output_shows_neither_the_code_nor_a_key() {
    let (who, code) = (parties(1, 2), code("48217730"));
    let (exchange, share) = ClientExchange::begin(&code, &who);
    let (waiting, _) = HostExchange::answer(&code, &who, &share).unwrap();

    let text = format!("{exchange:?} {waiting:?}");

    assert!(!text.contains("48217730"), "{text}");
    assert!(text.contains("ConfirmationKeys"), "{text}");
    assert!(!text.contains("Key("), "{text}");
}
