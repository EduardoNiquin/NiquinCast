//! The clients that are attended to, each on a thread of its own.

use std::sync::Arc;
use std::thread::{self, ScopedJoinHandle};
use std::time::{Duration, Instant};

use super::visit::{PARTING, Visit};

/// How often a host that has stopped looks whether its clients have left.
const LAST_LOOKS: Duration = Duration::from_millis(5);

/// The clients that are attended to. Those that are left when this is
/// dropped are hung up on: nobody would look after them any more.
#[derive(Default)]
pub(super) struct Attendance<'scope>(Vec<Attended<'scope>>);

/// A client that is attended to.
struct Attended<'scope> {
    thread: ScopedJoinHandle<'scope, ()>,
    visit: Arc<Visit>,
    /// Whether the host did not know it when it came.
    is_stranger: bool,
}

impl<'scope> Attendance<'scope> {
    /// Counts in a client that `thread` attends to.
    pub(super) fn add(
        &mut self,
        thread: ScopedJoinHandle<'scope, ()>,
        visit: Arc<Visit>,
        is_stranger: bool,
    ) {
        self.0.push(Attended {
            thread,
            visit,
            is_stranger,
        });
    }

    /// How many there are.
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// How many of them the host did not know when they came.
    pub(super) fn strangers(&self) -> usize {
        self.0.iter().filter(|client| client.is_stranger).count()
    }

    /// Hangs up on those that should have left, and forgets those that have.
    pub(super) fn look_after(&mut self, now: Instant) {
        self.hang_up_on(|visit| visit.is_overdue(now));
        self.forget_the_gone();
    }

    /// Waits until everybody has left, which the host has asked them to by
    /// stopping. Those that take too long are hung up on.
    pub(super) fn see_off(mut self) {
        let deadline = Instant::now() + PARTING;
        while !self.0.is_empty() {
            let now = Instant::now();
            self.hang_up_on(|visit| now >= deadline || visit.is_overdue(now));
            self.forget_the_gone();
            thread::sleep(LAST_LOOKS);
        }
    }

    fn hang_up_on(&self, is_to_go: impl Fn(&Visit) -> bool) {
        for client in &self.0 {
            if is_to_go(&client.visit) {
                client.visit.hang_up();
            }
        }
    }

    /// Forgets the clients whose thread has ended. A panic on one goes on
    /// here: it is a fault of the host, not of a client.
    fn forget_the_gone(&mut self) {
        while let Some(gone) = self.0.iter().position(|c| c.thread.is_finished()) {
            if let Err(panic) = self.0.swap_remove(gone).thread.join() {
                std::panic::resume_unwind(panic);
            }
        }
    }
}

impl Drop for Attendance<'_> {
    fn drop(&mut self) {
        self.hang_up_on(|_| true);
    }
}
