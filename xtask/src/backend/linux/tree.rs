//! A tree of programs on Linux: everything below this one.
//!
//! The programs stay in the process group of this one, so that an interrupt
//! from the terminal, or from `timeout`, still reaches them all. What
//! outlives its parent is handed to this program instead of to the system's
//! first one, and so is found as well.

use std::collections::HashMap;
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use rustix::process::{Pid, Signal, getpid, kill_process, set_child_subreaper};

/// How long programs that were killed may take to be gone. One that waits
/// for a device cannot be ended before the device answers.
const PATIENCE: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Held by the one tree there may be: whatever is below this program is
/// taken for a part of it.
static ONLY_TREE: Mutex<()> = Mutex::new(());

/// A program and everything it starts, which ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Tree {
    root: Child,
    _only: MutexGuard<'static, ()>,
}

impl Tree {
    /// Starts `command`, once no other tree is left.
    pub(crate) fn start(command: &mut Command) -> io::Result<Self> {
        let only = ONLY_TREE.lock().unwrap_or_else(PoisonError::into_inner);
        set_child_subreaper(Some(getpid()))?;
        Ok(Self {
            root: command.spawn()?,
            _only: only,
        })
    }

    /// The program that was started.
    pub(crate) fn root(&mut self) -> &mut Child {
        &mut self.root
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let started = Instant::now();
        // More than once: a program may start another while it is looked for.
        while let Ok(programs) = below(getpid())
            && !programs.is_empty()
            && started.elapsed() < PATIENCE
        {
            for program in programs {
                // One that ended meanwhile is as good as killed.
                let _ = kill_process(program, Signal::KILL);
            }
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Every program that was started by `ancestor`, or by one that was, and
/// still runs.
fn below(ancestor: Pid) -> io::Result<Vec<Pid>> {
    let mut children: HashMap<Pid, Vec<(Pid, bool)>> = HashMap::new();
    for entry in fs::read_dir("/proc")? {
        // Not every entry is a program, and one may end while it is read.
        if let Some(pid) = entry?
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            && let Some(pid) = Pid::from_raw(pid)
            && let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some((parent, runs)) = parent_in(&stat)
        {
            children.entry(parent).or_default().push((pid, runs));
        }
    }

    let mut found = Vec::new();
    let mut pending = vec![ancestor];
    while let Some(parent) = pending.pop() {
        for (pid, runs) in children.remove(&parent).unwrap_or_default() {
            pending.push(pid);
            if runs {
                found.push(pid);
            }
        }
    }
    Ok(found)
}

/// The parent of a program and whether it still runs, from its line in
/// `/proc/<pid>/stat`: `pid (name) state parent ...`. One that has ended is
/// listed until its parent asks how.
fn parent_in(stat: &str) -> Option<(Pid, bool)> {
    // The name is whatever the program chose, parentheses and spaces too.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?;
    let parent = Pid::from_raw(fields.next()?.parse().ok()?)?;
    Some((parent, !matches!(state, "Z" | "X")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_program_does_not_hide_its_parent() {
        let parent = Pid::from_raw(41);

        for (line, runs) in [
            ("42 (cargo) S 41 42 1 0", true),
            ("42 (a) Z 7 (b) R 41 42 1 0", true),
            ("42 (gone) Z 41 42 1 0", false),
        ] {
            assert_eq!(parent_in(line), parent.map(|parent| (parent, runs)));
        }
        // The first program of the system has none.
        assert_eq!(parent_in("1 (systemd) S 0 1 1 0"), None);
    }
}
