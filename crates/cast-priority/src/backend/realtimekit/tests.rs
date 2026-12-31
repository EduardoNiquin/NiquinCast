//! What the service is asked, over a connection to one without a bus.

use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::Instant;

use zbus::{fdo, interface};

use super::*;

/// A service that takes the threads it is asked for, or refuses.
struct Service {
    asked: Sender<(u64, u32)>,
    refuses: bool,
}

#[interface(name = "org.freedesktop.RealtimeKit1")]
impl Service {
    fn make_thread_realtime(&self, thread: u64, priority: u32) -> fdo::Result<()> {
        self.asked.send((thread, priority)).unwrap();
        if self.refuses {
            return Err(fdo::Error::AccessDenied("not today".to_owned()));
        }
        Ok(())
    }
}

/// Somebody who asks a service that `refuses` or not, and what it is asked.
/// The service goes on until the runtime is dropped.
fn asking(refuses: bool) -> (Asking, Receiver<(u64, u32)>, Runtime) {
    let (sender, asked) = mpsc::channel();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let handle = runtime.handle().clone();
    let sender = Mutex::new(sender);
    let asking = Asking::over(move || {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let service = Service {
            asked: sender.lock().unwrap().clone(),
            refuses,
        };
        handle.spawn(async move {
            let service = connection::Builder::unix_stream(theirs)
                .server(zbus::Guid::generate())
                .p2p()
                .serve_at(SERVICE_PATH, service)
                .build()
                .await
                .unwrap();
            // For as long as anybody is there.
            std::future::pending::<()>().await;
            drop(service);
        });
        connection::Builder::unix_stream(ours).p2p()
    });
    (asking.unwrap(), asked, runtime)
}

/// How long a thread may run here without a pause: less than what ends the
/// process.
const AT_THE_MOST: Duration = Duration::from_millis(130);

/// Whether the thread that calls this is one of real time.
#[allow(unsafe_code, reason = "Linux is asked through an unsafe call")]
fn is_put_first() -> bool {
    // SAFETY: a plain system call about this thread.
    let policy = unsafe { libc::sched_getscheduler(0) };
    policy & !libc::SCHED_RESET_ON_FORK == libc::SCHED_RR
}

/// The number of the thread that calls this, by another way.
fn this_thread() -> u64 {
    let place = std::fs::read_link("/proc/thread-self").unwrap();
    place
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn the_service_is_asked_for_each_thread_that_asks_and_for_the_least_priority() {
    let (asking, asked, _service) = asking(false);

    asking.for_this_thread();
    let other = thread::scope(|threads| {
        let other = threads.spawn(|| {
            asking.for_this_thread();
            this_thread()
        });
        other.join().unwrap()
    });

    assert_eq!(asked.recv_timeout(PATIENCE).unwrap(), (this_thread(), 1));
    assert_eq!(asked.recv_timeout(PATIENCE).unwrap(), (other, 1));
}

#[test]
fn a_service_that_refuses_one_thread_is_asked_for_the_next() {
    let (asking, asked, _service) = asking(true);

    asking.for_this_thread();
    asking.for_this_thread();

    for _ in 0..2 {
        assert_eq!(asked.recv_timeout(PATIENCE).unwrap(), (this_thread(), 1));
    }
}

#[test]
#[ignore = "needs RealtimeKit on the system bus"]
fn a_thread_is_put_first_until_it_runs_for_too_long() {
    let asking = Asking::begin().unwrap();
    asking.for_this_thread();
    let asked_at = Instant::now();
    while !is_put_first() {
        assert!(asked_at.elapsed() < PATIENCE, "the service did nothing");
        thread::sleep(Duration::from_millis(5));
    }

    let began = Instant::now();
    while is_put_first() && began.elapsed() < AT_THE_MOST {}

    assert!(!is_put_first(), "still first after {:?}", began.elapsed());
    assert!(began.elapsed() > Duration::from_millis(50));
}
