//! The list that Windows keeps, for each user, of the programs that it starts
//! when they log in. A program may write its own user's without being an
//! administrator.

use std::io::{self, ErrorKind};

use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

use super::run_list;
use crate::login::AtLogin;
use crate::program;

/// The interface, which starts a host by the settings of its user, and has no
/// console that Windows would show.
const INTERFACE: &str = "niquincast";

/// What the program is called in the list.
const NAME: &str = "NiquinCast";
const LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where the task manager and the settings keep what their user turned off.
/// Only read here: whoever turned it off there turns it on there.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Where the policy is that has Windows pass over the list of a user, "Do not
/// process the legacy run list"
/// ([Microsoft](https://learn.microsoft.com/windows/client-management/mdm/policy-csp-admx-logon)).
const POLICIES: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const PASSED_OVER: &str = "DisableCurrentUserRun";

/// Where Windows keeps this: for its user, and for all of them.
const REGISTRY: Registry<'_> = Registry {
    user: CURRENT_USER,
    machine: LOCAL_MACHINE,
};

pub(crate) fn state() -> io::Result<AtLogin> {
    REGISTRY.state_of(&interface()?)
}

pub(crate) fn set(is_to_start: bool) -> io::Result<()> {
    REGISTRY.set(&interface()?, is_to_start)
}

fn interface() -> io::Result<String> {
    let interface = program::beside_this_one(INTERFACE)?;
    Ok(interface.to_string_lossy().into_owned())
}

struct Registry<'a> {
    user: &'a Key,
    machine: &'a Key,
}

impl Registry<'_> {
    fn state_of(&self, program: &str) -> io::Result<AtLogin> {
        let listed = found(self.user.open(LIST).and_then(|list| list.get_string(NAME)))?;
        let approved = self.user.open(APPROVED);
        let approved = found(approved.and_then(|list| list.get_value(NAME)))?;
        let mut is_forbidden = false;
        for whose in [self.user, self.machine] {
            let policies = whose.open(POLICIES);
            let set = found(policies.and_then(|policies| policies.get_u32(PASSED_OVER)))?;
            is_forbidden |= set.is_some_and(|set| set != 0);
        }
        Ok(run_list::state(
            program,
            listed.as_deref(),
            approved.as_deref(),
            is_forbidden,
        ))
    }

    fn set(&self, program: &str, is_to_start: bool) -> io::Result<()> {
        let list = self.user.create(LIST)?;
        if is_to_start {
            list.set_string(NAME, run_list::command(program))?;
        } else {
            found(list.remove_value(NAME))?;
        }
        Ok(())
    }
}

/// What was `read`, or nothing if there is no such key or no such value.
fn found<T>(read: windows_registry::Result<T>) -> io::Result<Option<T>> {
    match read.map_err(io::Error::from) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use windows_registry::Type;

    use super::*;
    use crate::login::Obstacle;

    const PROGRAM: &str = r"C:\Users\Zoë\niquincast.exe";

    /// Two keys that stand for those of the user and of the machine, in a
    /// place of their own that goes when this is dropped.
    struct Scratch(String);

    impl Scratch {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            Self(format!(r"Software\NiquinCast-tests\{id}-{name}"))
        }

        fn key(&self, whose: &str) -> Key {
            CURRENT_USER.create(format!(r"{}\{whose}", self.0)).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.0);
        }
    }

    #[test]
    fn what_is_set_is_what_windows_has_whoever_set_it() {
        let scratch = Scratch::new("set");
        let (user, machine) = (&scratch.key("user"), &scratch.key("machine"));
        let registry = Registry { user, machine };
        let is_on = || {
            let state = registry.state_of(PROGRAM).unwrap();
            assert_eq!(state.obstacle, None);
            state.is_on
        };

        assert!(!is_on());
        // To take out what is not there is no error.
        registry.set(PROGRAM, false).unwrap();
        registry.set(PROGRAM, true).unwrap();
        assert!(is_on());
        // Somebody else takes it out, and puts it in again.
        let list = user.create(LIST).unwrap();
        list.remove_value(NAME).unwrap();
        assert!(!is_on());
        list.set_string(NAME, format!("\"{PROGRAM}\"")).unwrap();
        assert!(is_on());
        registry.set(PROGRAM, false).unwrap();
        assert!(!is_on());
    }

    #[test]
    fn what_keeps_windows_from_starting_it_is_read_and_left_as_it_is() {
        let scratch = Scratch::new("obstacles");
        let (user, machine) = (&scratch.key("user"), &scratch.key("machine"));
        let registry = Registry { user, machine };
        let obstacle = || registry.state_of(PROGRAM).unwrap().obstacle;
        registry.set(PROGRAM, true).unwrap();

        let approved = user.create(APPROVED).unwrap();
        approved
            .set_bytes(NAME, Type::Bytes, &[3, 0, 0, 0])
            .unwrap();
        assert_eq!(obstacle(), Some(Obstacle::TurnedOff));
        registry.set(PROGRAM, true).unwrap();
        assert_eq!(obstacle(), Some(Obstacle::TurnedOff));

        let policies = machine.create(POLICIES).unwrap();
        policies.set_u32(PASSED_OVER, 1).unwrap();
        assert_eq!(obstacle(), Some(Obstacle::Forbidden));
        policies.set_u32(PASSED_OVER, 0).unwrap();
        assert_eq!(obstacle(), Some(Obstacle::TurnedOff));
    }
}
