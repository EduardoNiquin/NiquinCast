use super::*;
use crate::ClientExchange;

const LASTING: Duration = Duration::from_secs(60);

fn fingerprint(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

/// A host, and the directory of what it knows.
struct Home {
    guests: Guests,
    directory: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownClients::in_directory(directory.path());
        Self {
            guests: Guests::new(fingerprint(0xF0), known, vec![fingerprint(0xEE)]),
            directory,
        }
    }

    fn invite(&self) -> Code {
        let guests = &self.guests;
        guests.invite(Rights::Watch, None, LASTING).unwrap()
    }

    /// The same list, as another program has it.
    fn elsewhere(&self) -> KnownClients {
        KnownClients::in_directory(self.directory.path())
    }
}

/// A code that is not `code`.
fn another_than(code: &Code) -> Code {
    let digits = code.to_string();
    let last = if digits.ends_with('0') { "1" } else { "0" };
    format!("{}{last}", &digits[..digits.len() - 1])
        .parse()
        .unwrap()
}

/// Goes as far as the proof as client `client` that was given `code`.
fn come(
    guests: &Guests,
    client: u8,
    code: &Code,
    now: Instant,
) -> Result<(Answered, Proof), TurnedAway> {
    let parties = Parties {
        client: fingerprint(client),
        host: fingerprint(0xF0),
    };
    let (exchange, share) = ClientExchange::begin(code, &parties);
    let (share, answered) = guests.answer(parties.client, &share, now)?;
    let (proof, _) = exchange.answer(&share)?;
    Ok((answered, proof))
}

/// Comes as client `client` that was given `code`.
fn pair(guests: &Guests, client: u8, code: &Code, now: Instant) -> Result<Paired, TurnedAway> {
    let (answered, proof) = come(guests, client, code, now)?;
    guests.settle(&answered, &proof, now)
}

#[test]
fn a_client_with_the_right_code_comes_in_from_then_on() {
    let home = Home::new();
    let guests = &home.guests;
    let name = Some("laptop".to_owned());
    let code = guests.invite(Rights::Control, name, LASTING).unwrap();
    assert_eq!(guests.admits(fingerprint(1)), None);

    let paired = pair(guests, 1, &code, Instant::now()).unwrap();

    assert_eq!(paired.client.name.as_deref(), Some("laptop"));
    assert_eq!(guests.admits(fingerprint(1)), Some(Rights::Control));
    assert_eq!(guests.admits(fingerprint(2)), None);
    // Also after the host was started again.
    assert_eq!(home.elsewhere().all().unwrap(), [paired.client]);
}

#[test]
fn a_code_is_good_for_one_client() {
    let home = Home::new();
    let code = home.invite();
    let now = Instant::now();
    // The second one has begun before the first is through.
    let (answered, proof) = come(&home.guests, 2, &code, now).unwrap();
    pair(&home.guests, 1, &code, now).unwrap();

    let begun_before = home.guests.settle(&answered, &proof, now);
    let begun_after = pair(&home.guests, 3, &code, now);

    for turned_away in [begun_before, begun_after] {
        assert!(matches!(turned_away, Err(TurnedAway::NotInvited)));
    }
    assert!(!home.guests.is_inviting(now));
    assert_eq!(home.guests.admits(fingerprint(2)), None);
}

#[test]
fn a_code_that_was_guessed_wrong_three_times_is_dead() {
    let home = Home::new();
    let (code, now) = (home.invite(), Instant::now());
    let wrong = another_than(&code);

    for left in [2, 1, 0] {
        assert!(home.guests.is_inviting(now));
        let guessed = pair(&home.guests, 1, &wrong, now);
        assert!(
            matches!(guessed, Err(TurnedAway::WrongCode { tries_left }) if tries_left == left),
            "with {left} left it gave {guessed:?}"
        );
    }

    assert!(!home.guests.is_inviting(now));
    let right = pair(&home.guests, 1, &code, now);
    assert!(matches!(right, Err(TurnedAway::NotInvited)), "{right:?}");
}

#[test]
fn guesses_that_are_begun_together_are_counted_one_by_one() {
    let home = Home::new();
    let (code, now) = (home.invite(), Instant::now());
    let wrong = another_than(&code);
    let mut begun: Vec<_> = (1..=4)
        .map(|client| come(&home.guests, client, &wrong, now).unwrap())
        .collect();
    begun.push(come(&home.guests, 5, &code, now).unwrap());

    let settled: Vec<_> = begun
        .iter()
        .map(|(answered, proof)| home.guests.settle(answered, proof, now))
        .collect();

    let dead = |settled: &Result<Paired, _>| matches!(settled, Err(TurnedAway::NotInvited));
    assert!(settled[..3].iter().all(|settled| !dead(settled)));
    // The fourth guess is not looked at, nor the fifth, which was right.
    assert!(settled[3..].iter().all(dead), "{settled:?}");
    assert_eq!(home.guests.admits(fingerprint(5)), None);
}

#[test]
fn a_client_that_leaves_before_its_proof_has_guessed_nothing() {
    let home = Home::new();
    let (code, now) = (home.invite(), Instant::now());

    for _ in 0..10 {
        come(&home.guests, 1, &another_than(&code), now).unwrap();
    }

    pair(&home.guests, 2, &code, now).unwrap();
}

#[test]
fn a_code_dies_when_its_time_has_run_out() {
    let home = Home::new();
    let begun = Instant::now();
    let code = home.invite();
    let (answered, proof) = come(&home.guests, 1, &code, begun).unwrap();
    assert!(home.guests.is_inviting(begun));
    assert!(!home.guests.expire(begun));

    let late = Instant::now() + LASTING;

    assert!(!home.guests.is_inviting(late));
    let settled = home.guests.settle(&answered, &proof, late);
    assert!(matches!(settled, Err(TurnedAway::NotInvited)));
    let came = come(&home.guests, 1, &code, late);
    assert!(matches!(came, Err(TurnedAway::NotInvited)));
    // It is said once.
    assert!(home.guests.expire(late));
    assert!(!home.guests.expire(late));
}

#[test]
fn a_new_invitation_takes_the_one_before_it_back() {
    let home = Home::new();
    let now = Instant::now();
    let older = home.invite();
    let (answered, proof) = come(&home.guests, 1, &older, now).unwrap();
    // Two of its guesses are gone.
    for _ in 0..2 {
        pair(&home.guests, 1, &another_than(&older), now).unwrap_err();
    }

    let newer = home.invite();

    let settled = home.guests.settle(&answered, &proof, now);
    assert!(matches!(settled, Err(TurnedAway::NotInvited)));
    let guessed = pair(&home.guests, 1, &another_than(&newer), now);
    assert!(matches!(
        guessed,
        Err(TurnedAway::WrongCode { tries_left: 2 })
    ));
    pair(&home.guests, 1, &newer, now).unwrap();
}

#[test]
fn a_client_that_another_program_forgets_does_not_come_in_any_more() {
    let home = Home::new();
    let code = home.invite();
    pair(&home.guests, 1, &code, Instant::now()).unwrap();
    assert_eq!(home.guests.admits(fingerprint(1)), Some(Rights::Watch));

    home.elsewhere().forget(&"01".repeat(4)).unwrap();

    assert_eq!(home.guests.admits(fingerprint(1)), None);
}

#[test]
fn nobody_who_was_paired_comes_in_when_the_list_is_damaged() {
    let home = Home::new();
    let code = home.invite();
    pair(&home.guests, 1, &code, Instant::now()).unwrap();
    let code = home.invite();
    let file = home.directory.path().join("clients.json");
    std::fs::write(&file, "{").unwrap();

    assert_eq!(home.guests.admits(fingerprint(1)), None);
    assert_eq!(home.guests.admits(fingerprint(2)), None);
    // Its user named this one, and did not have it in the file.
    assert_eq!(home.guests.admits(fingerprint(0xEE)), Some(Rights::Control));
    // Nor is anybody new let in who would not be remembered.
    let paired = pair(&home.guests, 2, &code, Instant::now());
    assert!(matches!(paired, Err(TurnedAway::NotKept(_))), "{paired:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
    assert!(!home.guests.is_inviting(Instant::now()));
}

#[test]
fn a_host_knows_whether_it_may_be_controlled_and_whether_anybody_comes_in() {
    let directory = tempfile::tempdir().unwrap();
    let known = || KnownClients::in_directory(directory.path());
    let guests = Guests::new(fingerprint(0xF0), known(), Vec::new());
    assert!(guests.is_nobody().unwrap());
    assert!(!guests.may_be_controlled().unwrap());

    let code = guests.invite(Rights::Watch, None, LASTING).unwrap();
    assert!(!guests.is_nobody().unwrap());
    pair(&guests, 1, &code, Instant::now()).unwrap();
    assert!(!guests.is_nobody().unwrap());
    assert!(!guests.may_be_controlled().unwrap());

    let code = guests.invite(Rights::Control, None, LASTING).unwrap();
    pair(&guests, 1, &code, Instant::now()).unwrap();
    assert!(guests.may_be_controlled().unwrap());

    let named = Guests::new(fingerprint(0xF0), known(), vec![fingerprint(2)]);
    assert!(named.may_be_controlled().unwrap());
}

#[test]
fn a_client_goes_by_its_name_and_one_without_by_how_its_fingerprint_begins() {
    let host = Home::new();
    let named = Some("Zoë".to_owned());
    let code = host.guests.invite(Rights::Watch, named, LASTING).unwrap();
    pair(&host.guests, 1, &code, Instant::now()).unwrap();
    let code = host.invite();
    pair(&host.guests, 2, &code, Instant::now()).unwrap();

    assert_eq!(host.guests.name_of(fingerprint(1)), "Zoë");
    assert_eq!(host.guests.name_of(fingerprint(2)), "02020202");
    // One that was named when the host was started.
    assert_eq!(host.guests.name_of(fingerprint(0xEE)), "eeeeeeee");
}

#[test]
fn the_user_of_a_host_sees_the_invitation_until_it_is_over() {
    let host = Home::new();
    let now = Instant::now();
    assert_eq!(host.guests.invited(now), None);

    let code = host.invite();

    let seen = host.guests.invited(now).unwrap();
    assert_eq!(seen.code, code);
    assert!(seen.until > now && seen.until <= Instant::now() + LASTING);
    assert_eq!(host.guests.invited(seen.until), None);
}

#[test]
fn an_invitation_that_was_taken_back_lets_nobody_in() {
    let host = Home::new();
    let code = host.invite();

    host.guests.uninvite();

    assert_eq!(host.guests.invited(Instant::now()), None);
    let paired = pair(&host.guests, 1, &code, Instant::now());
    assert!(matches!(paired, Err(TurnedAway::NotInvited)), "{paired:?}");
}
