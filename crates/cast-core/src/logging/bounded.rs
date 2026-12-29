//! A log file that does not grow without end.

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{self, FormatTime};

/// How much is logged in a day at the most. A day of much use takes some
/// 15 MB, so what gets here is a fault, or somebody who wants the disk full.
const MOST_IN_A_DAY: u64 = 64 * 1024 * 1024;

const DAY: Duration = Duration::from_hours(24);

/// Passes on what is written, up to so much a day. The files of the log are
/// one for each day, so none gets larger than that. What comes after is lost,
/// and the last line of the file says so.
pub(super) struct Bounded<W> {
    inner: W,
    most: u64,
    written: u64,
    /// The day that was written in, counted as the files are: in UTC.
    day: u64,
    now: fn() -> SystemTime,
}

impl<W: Write> Bounded<W> {
    /// Writes to `inner`, whose file of today has `written` bytes by now.
    pub(super) fn over(inner: W, written: u64) -> Self {
        let now = SystemTime::now;
        Self {
            inner,
            most: MOST_IN_A_DAY,
            written,
            day: day_of(now()),
            now,
        }
    }

    fn say_that_it_is_full(&mut self) -> io::Result<()> {
        let mut now = String::new();
        // It fails for a clock that is set to no year at all.
        let _ = time::SystemTime.format_time(&mut Writer::new(&mut now));
        writeln!(
            self.inner,
            r#"{{"timestamp":"{now}","level":"WARN","fields":{{"message":"the log of today is full: nothing more is kept until tomorrow"}},"target":"{}"}}"#,
            module_path!()
        )
    }
}

impl<W: Write> Write for Bounded<W> {
    /// Takes a whole line of the log at once, which is written whole or not
    /// at all.
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let today = day_of((self.now)());
        if today != self.day {
            self.day = today;
            self.written = 0;
        }
        let was_full = self.written >= self.most;
        let len = u64::try_from(line.len()).unwrap_or(u64::MAX);
        self.written = self.written.saturating_add(len);
        if self.written < self.most {
            self.inner.write_all(line)?;
        } else if !was_full {
            // Whatever is shorter and would still fit is lost too: a log with
            // a hole in it misleads.
            self.written = self.most;
            self.say_that_it_is_full()?;
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn day_of(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since.as_secs() / DAY.as_secs()
}

/// The size of the newest file in `directory` whose name begins with
/// `prefix`: the one that is written to, where one was just opened.
pub(super) fn size_of_the_newest(directory: &Path, prefix: &str) -> u64 {
    let files = std::fs::read_dir(directory).into_iter().flatten().flatten();
    // Their names have the day in them, so they are in its order.
    let of_the_log = files.filter(|file| file.file_name().to_string_lossy().starts_with(prefix));
    let newest = of_the_log.max_by_key(std::fs::DirEntry::file_name);
    newest
        .and_then(|file| file.metadata().ok())
        .map_or(0, |file| file.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log that may have 10 bytes a day, and has `written` of today.
    fn small(written: u64) -> Bounded<Vec<u8>> {
        Bounded {
            most: 10,
            ..Bounded::over(Vec::new(), written)
        }
    }

    fn lines(log: &Bounded<Vec<u8>>) -> Vec<String> {
        let text = String::from_utf8(log.inner.clone()).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn a_log_that_is_full_says_so_once_and_takes_what_comes_for_written() {
        let mut log = small(0);

        for line in ["one\n", "two\n", "three\n", "4\n", "five\n"] {
            log.write_all(line.as_bytes()).unwrap();
        }

        let lines = lines(&log);
        assert_eq!(lines[..2], ["one", "two"]);
        assert_eq!(lines.len(), 3, "{lines:?}");
        let last: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
        assert_eq!(last["level"], "WARN");
        let said = last["fields"]["message"].as_str().unwrap();
        assert!(said.contains("full"), "{said}");
        assert!(last["timestamp"].as_str().unwrap().starts_with("20"));
    }

    #[test]
    fn what_was_written_by_the_runs_before_counts() {
        let mut log = small(8);

        log.write_all(b"one\n").unwrap();

        assert_eq!(lines(&log).len(), 1);
        assert_ne!(lines(&log), ["one"]);
    }

    #[test]
    fn there_is_room_again_the_next_day() {
        let mut log = small(10);
        log.write_all(b"lost\n").unwrap();
        log.now = || SystemTime::now() + DAY;

        log.write_all(b"kept\n").unwrap();

        assert_eq!(lines(&log), ["kept"]);
    }

    #[test]
    fn the_newest_file_of_the_program_is_the_one_that_is_measured() {
        let directory = tempfile::tempdir().unwrap();
        let file = |name: &str, len| {
            std::fs::write(directory.path().join(name), vec![0; len]).unwrap();
        };
        assert_eq!(size_of_the_newest(directory.path(), "host."), 0);

        file("host.2026-12-28.jsonl", 1);
        file("host.2026-12-29.jsonl", 2);
        file("client.2026-12-30.jsonl", 3);

        assert_eq!(size_of_the_newest(directory.path(), "host."), 2);
    }
}
