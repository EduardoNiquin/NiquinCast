//! Keeps a program, with all it starts, from taking the memory of the whole
//! machine.
//!
//! When a gate goes past the limit that systemd keeps, the kernel kills a
//! program of it, and a desktop such as KDE's announces that the system is
//! low on memory and that applications should be closed. It means the gate
//! alone: the machine has memory left, and nothing needs closing. No test
//! here goes past a limit, so that nobody is told so for nothing.

use std::process::Command;

use crate::process;

/// A way to limit memory: a program that runs another one within a limit.
struct Keeper {
    /// The program and its arguments, given the limit in bytes. What follows
    /// them is the program to run.
    command: fn(u64) -> Vec<String>,
    /// Shell commands that succeed within the limit, given as `$0`, if it is
    /// really kept.
    proof: &'static str,
    /// What there is to say of the limit, after how much it is.
    terms: &'static str,
}

/// The ways there are, best first.
const KEEPERS: [Keeper; 2] = [
    // The kernel counts what all of the programs take together, and ends
    // the largest once that goes past the limit.
    Keeper {
        command: |limit| {
            vec![
                "systemd-run".to_owned(),
                "--user".to_owned(),
                "--scope".to_owned(),
                "--quiet".to_owned(),
                "--collect".to_owned(),
                format!("--property=MemoryMax={limit}"),
                "--property=MemorySwapMax=0".to_owned(),
                "--".to_owned(),
            ]
        },
        // Its group is the last field of the line: `0::/user.slice/...`.
        proof: r#"read -r group < /proc/self/cgroup &&
            read -r limit < "/sys/fs/cgroup${group#0::}/memory.max" &&
            read -r swap < "/sys/fs/cgroup${group#0::}/memory.swap.max" &&
            [ "$limit $swap" = "$0 0" ]"#,
        terms: "in all, by systemd",
    },
    // Without systemd, as in a container: a program that asks for more than
    // the limit is refused it. Many small ones could still fill the machine.
    Keeper {
        command: |limit| vec!["prlimit".to_owned(), format!("--data={limit}")],
        proof: r#"[ "$(ulimit -d)" = "$(($0 / 1024))" ]"#,
        terms: "for each program, by prlimit, as systemd keeps no limit here",
    },
];

/// Has `command` run within `limit` bytes of memory, if this machine can
/// see to that. Returns what is run instead, and what there is to say of it.
///
/// Where `command` reads and writes is not taken over: say so afterwards.
pub(crate) fn within_memory(command: Command, limit: u64) -> (Command, String) {
    for keeper in &KEEPERS {
        if keeper.keeps(limit) {
            let note = format!("at most {} GiB {}", limit >> 30, keeper.terms);
            return (keeper.wrap(&command, limit), note);
        }
    }
    let note = "no limit on memory: neither systemd nor prlimit is there to keep one";
    (command, note.to_owned())
}

impl Keeper {
    /// `command`, run within `limit`.
    fn wrap(&self, command: &Command, limit: u64) -> Command {
        let words = (self.command)(limit);
        let mut wrapped = Command::new(&words[0]);
        wrapped
            .args(&words[1..])
            .arg(command.get_program())
            .args(command.get_args());
        if let Some(directory) = command.get_current_dir() {
            wrapped.current_dir(directory);
        }
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => wrapped.env(name, value),
                None => wrapped.env_remove(name),
            };
        }
        wrapped
    }

    /// Whether a program run this way finds itself within `limit`.
    fn keeps(&self, limit: u64) -> bool {
        let mut proof = Command::new("sh");
        proof.args(["-c", self.proof]).arg(limit.to_string());
        process::answer(&mut self.wrap(&proof, limit)).is_ok_and(|output| output.status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: u64 = 1 << 30;

    /// What the shell says to `script`, run by `keeper` within [`LIMIT`].
    fn said_within_the_limit(keeper: &Keeper, script: &str) -> String {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        let output = process::answer(&mut keeper.wrap(&command, LIMIT)).unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn systemd_is_asked_for_a_scope_with_the_limit_and_without_swap() {
        let wrapped = KEEPERS[0].wrap(&Command::new("cargo"), LIMIT);

        assert_eq!(wrapped.get_program(), "systemd-run");
        let args: Vec<_> = wrapped.get_args().collect();
        assert_eq!(
            args,
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--property=MemoryMax=1073741824",
                "--property=MemorySwapMax=0",
                "--",
                "cargo",
            ]
        );
    }

    #[test]
    fn a_program_finds_itself_within_the_limit() {
        let [systemd, prlimit] = &KEEPERS;
        // It comes with the tools that every distribution installs.
        assert!(prlimit.keeps(LIMIT));
        assert_eq!(said_within_the_limit(prlimit, "ulimit -d"), "1048576\n");

        // Systemd is not everywhere.
        if systemd.keeps(LIMIT) {
            let limits = r#"read -r group < /proc/self/cgroup
                cd "/sys/fs/cgroup${group#0::}" && cat memory.max memory.swap.max"#;
            assert_eq!(said_within_the_limit(systemd, limits), "1073741824\n0\n");
        }
    }

    #[test]
    fn a_limit_that_is_not_kept_is_not_claimed() {
        let careless = Keeper {
            command: |_| vec!["env".to_owned()],
            ..KEEPERS[1]
        };

        assert!(!careless.keeps(LIMIT));
    }

    #[test]
    fn a_program_runs_as_it_would_have_without_a_limit() {
        let directory = tempfile::tempdir().unwrap();
        let mut command = Command::new("sh");
        command
            .args(["-c", "echo \"$0 $KEPT $HOME $PWD\"", "one word"])
            .current_dir(directory.path())
            .env("KEPT", "kept")
            .env_remove("HOME");

        let (mut command, _) = within_memory(command, 1 << 30);
        let output = process::answer(&mut command).unwrap();

        let said = String::from_utf8(output.stdout).unwrap();
        let directory = directory.path().display();
        assert_eq!(said, format!("one word kept  {directory}\n"));
    }
}
