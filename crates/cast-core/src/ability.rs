//! What a machine can do with the backends a program was built with.
//!
//! A program has several backends for one thing, and only the machine it runs
//! on tells which of them work. Each layer says so of its own in this form,
//! which a program logs, or hands to another that shows it (ADR 0066).

use std::borrow::Cow;
use std::error::Error;

use serde::{Deserialize, Serialize};

use crate::app;

/// One thing a program does through a backend, and what came of trying those
/// it has for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ability {
    /// What it is, such as "decode HEVC".
    pub what: String,
    /// The backends, in the order the program takes them: it uses the first
    /// that works.
    pub ways: Vec<Way>,
}

/// One backend, tried on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    /// What the backend is called.
    pub backend: Cow<'static, str>,
    /// How it does it here, or why it does not.
    pub outcome: Result<String, String>,
}

impl Way {
    /// The way of `backend`, which works as `how` says unless trying it
    /// failed. Of a failure it keeps every cause.
    pub fn tried<T, E: Error + 'static>(
        backend: &'static str,
        how: &str,
        outcome: Result<T, E>,
    ) -> Self {
        Self {
            backend: backend.into(),
            outcome: outcome
                .map(|_| how.to_owned())
                .map_err(|failure| app::chain(&failure)),
        }
    }
}

impl Ability {
    /// Writes to the log what came of each backend, a line for each, and a
    /// warning if none works or there is none.
    pub fn log(&self) {
        let what = self.what.as_str();
        let mut used = false;
        for Way { backend, outcome } in &self.ways {
            let backend = backend.as_ref();
            match outcome {
                Ok(how) if used => tracing::info!(what, backend, how, "works too"),
                Ok(how) => {
                    used = true;
                    tracing::info!(what, backend, how, "works, and is used");
                }
                Err(why) => tracing::info!(what, backend, why, "does not work"),
            }
        }
        if self.ways.is_empty() {
            tracing::warn!(what, "this program cannot on this system");
        } else if !used {
            tracing::warn!(what, "this machine cannot");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Keeps what is logged.
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);

    impl Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The lines that logging `ways` of decoding leaves, without their time.
    fn logged(ways: Vec<Way>) -> Vec<String> {
        let kept = Kept::default();
        let writer = kept.clone();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_target(false)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let what = "decode HEVC".to_owned();
        tracing::subscriber::with_default(subscriber, || Ability { what, ways }.log());
        let bytes = kept.0.lock().unwrap().clone();
        let text = String::from_utf8(bytes).unwrap();
        text.lines().map(|line| line.trim().to_owned()).collect()
    }

    fn works(backend: &'static str) -> Way {
        Way::tried(backend, "well", Ok::<_, io::Error>(()))
    }

    fn fails(backend: &'static str) -> Way {
        Way::tried(backend, "well", Err::<(), _>(io::Error::other("no card")))
    }

    #[test]
    fn the_first_backend_that_works_is_the_one_that_is_used() {
        assert_eq!(
            logged(vec![fails("one"), works("two"), works("three")]),
            [
                r#"INFO does not work what="decode HEVC" backend="one" why="no card""#,
                r#"INFO works, and is used what="decode HEVC" backend="two" how="well""#,
                r#"INFO works too what="decode HEVC" backend="three" how="well""#,
            ]
        );
    }

    #[test]
    fn what_no_backend_does_is_warned_of() {
        let without_a_backend = r#"WARN this program cannot on this system what="decode HEVC""#;
        let with_one = r#"WARN this machine cannot what="decode HEVC""#;

        assert_eq!(logged(Vec::new()), [without_a_backend]);
        assert_eq!(logged(vec![fails("one")])[1..], [with_one]);
    }
}
