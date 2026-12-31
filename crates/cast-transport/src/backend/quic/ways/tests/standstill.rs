//! What stands still for a moment, and is no path that died.

use super::router::Router;
use super::*;

/// A host that sends pictures as it does a stream, until told to stop.
struct Streaming {
    over: Arc<AtomicBool>,
    threads: [JoinHandle<()>; 2],
    /// How many pictures its client has.
    shown: Arc<AtomicU32>,
    interrupted: Arc<AtomicU32>,
}

impl Streaming {
    /// Takes both ends of `machines`, which stay as they are otherwise.
    fn between(host: Connection, client: Connection) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let [shown, interrupted] = [(); 2].map(|()| Arc::<AtomicU32>::default());
        let sending = thread::spawn({
            let (over, interrupted) = (Arc::clone(&over), Arc::clone(&interrupted));
            let mut sender = host.sender;
            move || {
                while !over.load(Ordering::Relaxed) {
                    if sender.was_interrupted() {
                        interrupted.fetch_add(1, Ordering::Relaxed);
                    }
                    if !sender.is_congested() {
                        sender.send(Delivery::Unreliable, vec![1; 20_000]).unwrap();
                    }
                    thread::sleep(Duration::from_millis(16));
                }
            }
        });
        let taking = thread::spawn({
            let (over, shown) = (Arc::clone(&over), Arc::clone(&shown));
            move || {
                // Without the one half it would be gone.
                let (mut receiver, _sender) = (client.receiver, client.sender);
                while !over.load(Ordering::Relaxed) {
                    if let Ok(Received::Message(..)) = receiver.recv(Duration::from_millis(50)) {
                        shown.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        });
        Self {
            over,
            threads: [sending, taking],
            shown,
            interrupted,
        }
    }

    fn shown(&self) -> u32 {
        self.shown.load(Ordering::Relaxed)
    }

    /// Ends it, and says how often the host was told that it was interrupted.
    fn interrupted(self) -> u32 {
        self.over.store(true, Ordering::Relaxed);
        for thread in self.threads {
            thread.join().unwrap();
        }
        self.interrupted.load(Ordering::Relaxed)
    }
}

#[test]
fn a_network_that_stands_still_for_a_moment_does_not_cost_the_path() {
    thread::scope(|threads| {
        for still in [300, 700, 2_000].map(Duration::from_millis) {
            threads.spawn(move || {
                let Machines {
                    host,
                    client,
                    first,
                    path,
                    meddler: _meddler,
                    listener: _listener,
                    ..
                } = Machines::connected();
                let streaming = Streaming::between(host, client);
                assert!(eventually(|| streaming.shown() > 60));

                for relay in [&first, &path] {
                    cut(relay);
                }
                thread::sleep(still);
                for relay in [&first, &path] {
                    mend(relay);
                }
                // It goes on, and by the path.
                let before = (streaming.shown(), path.totals().to_client.forwarded);
                assert!(eventually(|| streaming.shown() > before.0 + 30));
                assert!(path.totals().to_client.forwarded > before.1 + 30);

                assert_eq!(streaming.interrupted(), 0, "after {still:?}");
            });
        }
    });
}

#[test]
fn the_first_way_carries_pictures_once_it_is_back_from_a_standstill_that_the_path_is_not() {
    for moves in [false, true] {
        let mut router = None;
        let machines = Machines::connected_through(
            link(Duration::from_millis(30)),
            link(Duration::from_millis(3)),
            |host| router.insert(Router::before(host)).address(),
        );
        let Machines {
            mut host,
            mut client,
            first,
            path,
            listener: _listener,
            meddler: _meddler,
            ..
        } = machines;

        cut(&path);
        cut(&first);
        thread::sleep(Duration::from_millis(1_500));
        if moves {
            router.as_ref().unwrap().gives_another_address();
        }
        mend(&first);
        assert!(interrupted_after(&mut host).is_some(), "moves: {moves}");

        // No picture of the size that the path carried, which takes this one
        // seconds.
        let carries = host.sender.capacity();
        assert!(
            carries.is_some_and(|bits| bits < 4_000_000),
            "{carries:?}, moves: {moves}"
        );
        let picture = vec![7; 20_000];
        host.sender
            .send(Delivery::Unreliable, picture.clone())
            .unwrap();
        assert_eq!(next(&mut client.receiver), picture);
    }
}
