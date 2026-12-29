//! What the firewall of this computer does with those who want to come in.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use crate::machine::Machine;

/// How often to look whether the firewall was told otherwise: an
/// administrator who has done something about it wants to see that it helped.
const LOOK_INTERVAL: Duration = Duration::from_secs(5);

/// Looks at the firewall while others are to come in.
#[derive(Default)]
pub(super) struct Firewall {
    /// What an administrator can do, if it keeps them out.
    pub(super) remedy: Option<String>,
    looking: Option<Receiver<Option<String>>>,
    looked_at: Option<SystemTime>,
}

impl Firewall {
    /// Looks again if it is time to and others `are_to_come_in`. If not, what
    /// it does is of no interest.
    pub(super) fn refresh(&mut self, machine: &dyn Machine, are_to_come_in: bool) {
        if !are_to_come_in {
            *self = Self::default();
            return;
        }
        if let Some(looking) = &self.looking {
            match looking.try_recv() {
                Ok(remedy) => self.remedy = remedy,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            self.looking = None;
        }
        let now = machine.now();
        let is_fresh = |at: SystemTime| now.duration_since(at).is_ok_and(|ago| ago < LOOK_INTERVAL);
        if !self.looked_at.is_some_and(is_fresh) {
            self.looked_at = Some(now);
            self.looking = Some(machine.remedy_for_the_firewall());
        }
    }
}
