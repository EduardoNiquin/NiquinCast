use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use cast_identity::{Guests, KnownClients};

use cast_core::going::By;

use super::*;

/// Longer than anything here takes: a test that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(10);

fn fingerprint(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

fn order() -> HostOrder {
    HostOrder {
        listen: "192.0.2.1:5000".parse().unwrap(),
        direct: true,
        server: Some("find.example".to_owned()),
        sound: false,
        megabits: std::num::NonZeroU32::MIN,
        keep_awake: true,
        display: None,
    }
}

/// A host that does nothing but remember what it was asked for.
#[derive(Default)]
struct Pretended {
    client: Mutex<Option<(Fingerprint, Rights)>>,
    going: Mutex<Option<Going>>,
    is_findable: Mutex<Option<bool>>,
    has_icon: Mutex<Option<bool>>,
    short_name: Mutex<Option<String>>,
    /// Whether its desktop says no.
    is_refused: AtomicBool,
    /// Whether nobody answers its desktop.
    is_waiting: AtomicBool,
    asked: AtomicU32,
    is_over: AtomicBool,
}

impl Attended for Pretended {
    fn client(&self) -> Option<(Fingerprint, Rights)> {
        *self.client.lock().unwrap()
    }

    fn going(&self) -> Option<Going> {
        *self.going.lock().unwrap()
    }

    fn short_name(&self) -> Option<String> {
        self.short_name.lock().unwrap().clone()
    }

    fn is_findable(&self) -> Option<bool> {
        *self.is_findable.lock().unwrap()
    }

    fn has_icon(&self) -> Option<bool> {
        *self.has_icon.lock().unwrap()
    }

    fn allow_control(&self) -> Result<(), Trouble> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + PATIENCE;
        while self.is_waiting.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if self.is_refused.load(Ordering::SeqCst) {
            return Err(Trouble::NoControl);
        }
        Ok(())
    }

    fn stop(&self) {
        self.is_over.store(true, Ordering::SeqCst);
    }
}

/// A host at its desk, and somebody who comes to it.
struct Scene {
    directory: tempfile::TempDir,
    host: Arc<Pretended>,
    guests: Arc<Guests>,
    visitor: Visitor,
    attending: Option<thread::JoinHandle<()>>,
}

impl Scene {
    fn begun() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let known = KnownClients::in_directory(&directory.path().join("paired"));
        let guests = Arc::new(Guests::new(fingerprint(0), known, Vec::new()));
        let host = Arc::new(Pretended::default());
        let desk = Desk::taken_in(directory.path(), order()).unwrap().unwrap();
        let attending = thread::spawn({
            let (guests, host) = (Arc::clone(&guests), Arc::clone(&host));
            move || {
                let attended: Arc<dyn Attended> = Arc::<Pretended>::clone(&host);
                desk.attend(&guests, &attended, || host.is_over.load(Ordering::SeqCst));
            }
        });
        Self {
            visitor: Visitor::of(directory.path()),
            directory,
            host,
            guests,
            attending: Some(attending),
        }
    }

    /// What the host says once that is as `wanted`.
    fn says(&self, wanted: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let status = self.visitor.look().unwrap().expect("a host runs");
            if wanted(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "the host says {status:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whether the host has taken all that it was asked for.
    fn directory_is_cleared(&self) -> bool {
        let entries = std::fs::read_dir(self.directory.path()).unwrap();
        entries
            .filter_map(|entry| Some(entry.ok()?.path().extension()? == ASK_EXTENSION))
            .all(|is_ask| !is_ask)
    }

    /// What the host says once it has answered `ask`.
    fn asked(&self, ask: &Ask) -> (Status, Option<Trouble>) {
        let id = self.visitor.ask(ask).unwrap();
        let status = self.says(|status| status.answer_to(&id).is_some());
        let trouble = status.answer_to(&id).unwrap().trouble;
        (status, trouble)
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.host.stop();
        if let Some(attending) = self.attending.take() {
            let _ = attending.join();
        }
    }
}

fn invite(may: Rights) -> Ask {
    Ask::Invite { may, name: None }
}

#[test]
fn nobody_is_at_a_desk_without_a_host_and_somebody_is_as_soon_as_there_is_one() {
    let directory = tempfile::tempdir().unwrap();
    let visitor = Visitor::of(directory.path());
    assert_eq!(visitor.look().unwrap(), None);

    let desk = Desk::taken_in(directory.path(), order()).unwrap().unwrap();
    let starting = Status {
        order: Some(order()),
        ..Status::default()
    };
    assert_eq!(visitor.look().unwrap(), Some(starting));
    let address = "192.0.2.1:47800".parse().unwrap();
    desk.listens_on(address);
    assert_eq!(visitor.look().unwrap().unwrap().address, Some(address));

    drop(desk);
    assert_eq!(visitor.look().unwrap(), None);
}

#[test]
fn a_host_that_crashed_is_not_taken_for_one_that_runs() {
    let directory = tempfile::tempdir().unwrap();
    // What it said last is still there, and nobody has the lock.
    for file in [LOCK, STATUS] {
        std::fs::write(directory.path().join(file), "{}").unwrap();
    }

    assert_eq!(Visitor::of(directory.path()).look().unwrap(), None);
}

#[test]
fn a_desk_is_free_once_its_host_has_left_whoever_still_has_the_lock_open() {
    let directory = tempfile::tempdir().unwrap();
    let desk = Desk::taken_in(directory.path(), order()).unwrap().unwrap();
    // As a program has it that is being started at this moment.
    let copy = desk.lock.try_clone().unwrap();

    drop(desk);

    assert_eq!(Visitor::of(directory.path()).look().unwrap(), None);
    drop(copy);
}

#[test]
fn a_desk_is_for_one_host() {
    let directory = tempfile::tempdir().unwrap();
    let first = Desk::taken_in(directory.path(), order()).unwrap().unwrap();
    first.listens_on("192.0.2.1:1".parse().unwrap());

    assert!(Desk::taken_in(directory.path(), order()).unwrap().is_none());

    // The second one took nothing from it.
    let said = Visitor::of(directory.path()).look().unwrap().unwrap();
    assert!(said.address.is_some());
    drop(first);
    assert!(Desk::taken_in(directory.path(), order()).unwrap().is_some());
}

#[test]
fn what_was_asked_of_a_host_that_is_gone_is_not_asked_of_the_next_one() {
    let directory = tempfile::tempdir().unwrap();
    let visitor = Visitor::of(directory.path());
    visitor.ask(&Ask::Stop).unwrap();

    let desk = Desk::taken_in(directory.path(), order()).unwrap().unwrap();

    assert_eq!(desk.asks().unwrap(), []);
}

#[test]
fn a_host_that_is_asked_for_a_code_shows_it_until_it_is_taken_back() {
    let scene = Scene::begun();

    let (status, trouble) = scene.asked(&invite(Rights::Watch));

    assert_eq!(trouble, None);
    let shown = match status.invitation {
        Some(shown) => shown,
        None => scene.says(|s| s.invitation.is_some()).invitation.unwrap(),
    };
    let invited = scene.guests.invited(Instant::now()).unwrap();
    assert_eq!(shown.code, invited.code.to_string());
    assert_eq!(shown.may, Rights::Watch);
    let lasts = shown.until.duration_since(SystemTime::now()).unwrap();
    assert!(lasts <= Guests::CODE_LIFETIME && lasts + PATIENCE > Guests::CODE_LIFETIME);
    // Its time is not worked out again. If it were, it would be the same now
    // and then, but not each time.
    let watched_until = Instant::now() + LOOKS;
    while Instant::now() < watched_until {
        assert_eq!(scene.says(|_| true).invitation.as_ref(), Some(&shown));
        thread::sleep(Duration::from_millis(20));
    }

    // The server gives it a name a moment later.
    let name = Some("012-345-678".to_owned());
    scene.host.short_name.lock().unwrap().clone_from(&name);
    let named = |status: &Status| {
        let shown = status.invitation.as_ref();
        shown.is_some_and(|shown| shown.short_name.is_some())
    };
    let expected = Invitation {
        short_name: name,
        ..shown
    };
    assert_eq!(scene.says(named).invitation, Some(expected));

    scene.asked(&Ask::Uninvite);
    scene.says(|status| status.invitation.is_none());
    assert_eq!(scene.guests.invited(Instant::now()), None);
    assert_eq!(scene.host.asked.load(Ordering::SeqCst), 0);
}

/// Time for a host to look at its desk again, and some ten times.
const LOOKS: Duration = Duration::from_secs(1);

#[test]
fn a_code_to_control_the_machine_is_shown_only_if_its_desktop_agrees() {
    let scene = Scene::begun();
    scene.host.is_refused.store(true, Ordering::SeqCst);

    let (_, trouble) = scene.asked(&invite(Rights::Control));
    assert_eq!(trouble, Some(Trouble::NoControl));
    assert_eq!(scene.guests.invited(Instant::now()), None);

    scene.host.is_refused.store(false, Ordering::SeqCst);
    let (_, trouble) = scene.asked(&invite(Rights::Control));
    assert_eq!(trouble, None);
    let shown = scene.says(|status| status.invitation.is_some());
    assert_eq!(shown.invitation.unwrap().may, Rights::Control);
}

#[test]
fn the_desktop_is_asked_for_somebody_who_needs_no_code_and_none_is_shown() {
    let scene = Scene::begun();
    for (is_refused, wanted) in [(true, Some(Trouble::NoControl)), (false, None)] {
        scene.host.is_refused.store(is_refused, Ordering::SeqCst);

        let (_, trouble) = scene.asked(&Ask::AllowControl);

        assert_eq!(trouble, wanted);
        assert_eq!(scene.guests.invited(Instant::now()), None);
    }
}

#[test]
fn a_code_and_somebody_who_needs_none_wait_for_one_word_of_the_desktop_and_both_hear_it() {
    let scene = Scene::begun();
    for (is_refused, wanted) in [(true, Some(Trouble::NoControl)), (false, None)] {
        let asked_before = scene.host.asked.load(Ordering::SeqCst);
        scene.host.is_refused.store(is_refused, Ordering::SeqCst);
        scene.host.is_waiting.store(true, Ordering::SeqCst);
        let asks = [invite(Rights::Control), Ask::AllowControl]
            .map(|ask| scene.visitor.ask(&ask).unwrap());
        // Both are waiting by then.
        while !scene.directory_is_cleared() {
            thread::sleep(Duration::from_millis(1));
        }

        scene.host.is_waiting.store(false, Ordering::SeqCst);

        let status = scene.says(|status| asks.iter().all(|ask| status.answer_to(ask).is_some()));
        for ask in &asks {
            assert_eq!(status.answer_to(ask).unwrap().trouble, wanted);
        }
        let asked = scene.host.asked.load(Ordering::SeqCst);
        assert_eq!(asked - asked_before, 1, "the desktop was asked again");
        assert_eq!(
            scene.guests.invited(Instant::now()).is_some(),
            !is_refused,
            "a code is there if the desktop agreed"
        );
        // The host answers first, and shows the code a moment later.
        scene.says(|status| status.invitation.is_some() != is_refused);
    }
}

#[test]
fn a_code_that_is_taken_back_leaves_who_needs_none_waiting() {
    let scene = Scene::begun();
    scene.host.is_waiting.store(true, Ordering::SeqCst);
    let [_code, known] =
        [invite(Rights::Control), Ask::AllowControl].map(|ask| scene.visitor.ask(&ask).unwrap());
    let (_, trouble) = scene.asked(&Ask::Uninvite);
    assert_eq!(trouble, None);

    scene.host.is_waiting.store(false, Ordering::SeqCst);

    let status = scene.says(|status| status.answer_to(&known).is_some());
    assert_eq!(status.answer_to(&known).unwrap().trouble, None);
    assert_eq!(scene.guests.invited(Instant::now()), None);
}

#[test]
fn a_host_remembers_no_more_answers_than_somebody_looks_for() {
    let scene = Scene::begun();
    let first = scene.visitor.ask(&Ask::Uninvite).unwrap();
    for _ in 0..12 {
        scene.asked(&Ask::Uninvite);
    }

    let status = scene.says(|_| true);

    assert_eq!(status.answers_before.len(), 8);
    assert_eq!(status.answer_to(&first), None);
}

#[test]
fn a_host_stops_when_it_is_asked_to_also_while_its_desktop_waits_for_an_answer() {
    let mut scene = Scene::begun();
    scene.host.is_waiting.store(true, Ordering::SeqCst);
    scene.visitor.ask(&invite(Rights::Control)).unwrap();
    let deadline = Instant::now() + PATIENCE;
    while scene.host.asked.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the desktop was never asked");
        thread::sleep(Duration::from_millis(1));
    }

    scene.visitor.ask(&Ask::Stop).unwrap();

    let attending = scene.attending.take().unwrap();
    while !attending.is_finished() {
        assert!(Instant::now() < deadline, "the host did not stop");
        thread::sleep(Duration::from_millis(1));
    }
    scene.host.is_waiting.store(false, Ordering::SeqCst);
    // What it said is gone with it, and with that any code.
    assert!(!scene.directory.path().join(STATUS).exists());
}

#[test]
fn a_host_says_whom_it_streams_to() {
    let scene = Scene::begun();
    assert_eq!(scene.says(|_| true).client, None);

    *scene.host.client.lock().unwrap() = Some((fingerprint(7), Rights::Watch));

    let served = scene.says(|status| status.client.is_some()).client;
    let expected = Served {
        fingerprint: fingerprint(7),
        may: Rights::Watch,
    };
    assert_eq!(served, Some(expected));
    *scene.host.client.lock().unwrap() = None;
    scene.says(|status| status.client.is_none());
}

#[test]
fn a_host_says_how_its_stream_goes_and_anew_when_that_has_changed_for_a_person() {
    let going = |by, millis| Going {
        by,
        round_trip: Duration::from_millis(millis),
        is_path_declined: false,
    };
    let scene = Scene::begun();
    let goes = |now| *scene.host.going.lock().unwrap() = Some(now);
    goes(going(By::Server, 150));
    scene.says(|status| status.going == Some(going(By::Server, 150)));

    goes(going(By::Server, 158));
    thread::sleep(Duration::from_millis(400));
    let unchanged = scene.says(|_| true).going;
    assert_eq!(unchanged, Some(going(By::Server, 150)));

    for changed in [
        going(By::Server, 90),
        going(By::DirectPath, 90),
        going(By::DirectPath, 8),
    ] {
        goes(changed);
        scene.says(|status| status.going == Some(changed));
    }
}

#[test]
fn a_host_says_whether_its_icon_is_seen_and_a_server_finds_it() {
    let scene = Scene::begun();
    assert_eq!(scene.says(|_| true).has_icon, None);

    *scene.host.has_icon.lock().unwrap() = Some(true);
    *scene.host.is_findable.lock().unwrap() = Some(false);

    let is_told = |status: &Status| status.has_icon.is_some() && status.is_findable.is_some();
    let status = scene.says(is_told);
    assert_eq!(status.has_icon, Some(true));
    assert_eq!(status.is_findable, Some(false));
}

#[test]
fn something_that_a_host_does_not_know_is_answered_and_does_not_stop_it() {
    let scene = Scene::begun();
    let ask = scene.directory.path().join("0-strange.ask");
    std::fs::write(&ask, r#"{"Dance":{}}"#).unwrap();

    let answered = scene.says(|status| status.answer.is_some());

    assert_eq!(answered.answer.unwrap().trouble, Some(Trouble::Other));
    assert!(!ask.exists());
    scene.asked(&Ask::Uninvite);
}

#[test]
fn a_code_never_reaches_a_log() {
    let shown = Invitation {
        short_name: None,
        code: "1234-5678".to_owned(),
        may: Rights::Watch,
        until: SystemTime::now(),
    };

    assert!(!format!("{shown:?}").contains("1234"));
}

#[test]
fn a_host_of_an_earlier_version_that_still_runs_is_understood() {
    // What it says of its order has less in it.
    let earlier = r#"{"order":{"listen":"192.0.2.1:5000","direct":false,"server":null,
        "sound":true,"megabits":20},"address":"192.0.2.1:5000"}"#;

    let status: Status = serde_json::from_str(earlier).unwrap();

    assert!(!status.order.unwrap().keep_awake);
}
