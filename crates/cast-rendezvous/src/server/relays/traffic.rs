//! What the relay has passed on in a month, which is what rented servers have
//! a limit for.
//!
//! It is kept in a file, so that a server that is started anew goes on counting
//! where it was.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use cast_core::allowance::DATAGRAM_HEADERS;
use cast_identity::private;

const SECONDS_OF_A_DAY: u64 = 24 * 60 * 60;

/// Reasons why the traffic cannot be counted.
#[derive(Debug, thiserror::Error)]
pub(super) enum LedgerError {
    /// The file could not be read or written.
    #[error("could not use `{}`", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// Underlying failure.
        #[source]
        source: io::Error,
    },
    /// It holds something else than the traffic of a month.
    #[error("`{}` does not say how much traffic there was: put it right or remove it", .0.display())]
    NotUnderstood(PathBuf),
}

/// Bytes that left the server for the machines whose datagrams it passes on.
#[derive(Debug)]
pub(super) struct Traffic {
    file: PathBuf,
    /// The most there may be in a month, if there is a limit.
    most: Option<u64>,
    counted: Counted,
    /// What the file says, as far as is known.
    written: Counted,
    /// Whether it was said that the clock is behind.
    is_behind: bool,
}

/// The traffic of a month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counted {
    month: Month,
    bytes: u64,
}

/// A month of the calendar, by the clock of Greenwich.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Month {
    // In this order: the earlier month is the lesser one.
    year: u64,
    /// From 1.
    month: u64,
}

impl Traffic {
    /// Goes on as `file` says, if it is there, at `now`.
    pub(super) fn continued(
        file: PathBuf,
        most: Option<u64>,
        now: SystemTime,
    ) -> Result<Self, LedgerError> {
        let none = Counted {
            month: Month::of(now),
            bytes: 0,
        };
        let written = match std::fs::read_to_string(&file) {
            Ok(text) => match text.parse() {
                Ok(counted) => counted,
                Err(NotACount) => return Err(LedgerError::NotUnderstood(file)),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => none,
            Err(source) => return Err(LedgerError::Io { path: file, source }),
        };
        let mut traffic = Self {
            file,
            most,
            counted: written,
            written,
            is_behind: false,
        };
        traffic.look_at_the_calendar(now);
        // Whether it can be written is found out now, and not when it would
        // be lost.
        let page = traffic.page();
        page.write()?;
        traffic.is_written(&page);
        Ok(traffic)
    }

    /// Counts a datagram of `len` bytes that is to leave. Returns whether it
    /// may: a month whose traffic is used up has no more.
    pub(super) fn spend(&mut self, len: usize) -> bool {
        if self.is_used_up() {
            return false;
        }
        let len = u64::try_from(len + DATAGRAM_HEADERS).unwrap_or(u64::MAX);
        self.counted.bytes = self.counted.bytes.saturating_add(len);
        true
    }

    /// Whether there may be no more this month.
    pub(super) fn is_used_up(&self) -> bool {
        self.most.is_some_and(|most| self.counted.bytes >= most)
    }

    /// Bytes of this month so far.
    pub(super) fn of_this_month(&self) -> u64 {
        self.counted.bytes
    }

    /// Begins to count anew if a later month has begun by `now`.
    ///
    /// An earlier one is no month that has begun: a machine without a clock of
    /// its own starts in 1970, until it has asked for the time.
    pub(super) fn look_at_the_calendar(&mut self, now: SystemTime) {
        let month = Month::of(now);
        if month > self.counted.month {
            self.counted = Counted { month, bytes: 0 };
        }
        let is_behind = month < self.counted.month;
        if is_behind && !self.is_behind {
            tracing::warn!(
                file = %self.file.display(),
                "the clock of this machine is in an earlier month than the traffic that was \
                 counted: it is counted on for that month until the clock is past it"
            );
        }
        self.is_behind = is_behind;
    }

    /// What there is to be written down, if there is anything new. Writing
    /// takes as long as the disk does, so it is for whoever holds nothing up.
    pub(super) fn news(&self) -> Option<Page> {
        (self.written != self.counted).then(|| self.page())
    }

    /// Takes note that the file says what `page` does.
    pub(super) fn is_written(&mut self, page: &Page) {
        self.written = page.says;
    }

    fn page(&self) -> Page {
        Page {
            file: self.file.clone(),
            says: self.counted,
        }
    }
}

/// What the file is to say.
#[derive(Debug)]
pub(super) struct Page {
    file: PathBuf,
    says: Counted,
}

impl Page {
    pub(super) fn write(&self) -> Result<(), LedgerError> {
        let Self { file, says } = self;
        private::write(file, says.to_string().as_bytes()).map_err(|source| LedgerError::Io {
            path: file.clone(),
            source,
        })
    }
}

impl Month {
    fn of(now: SystemTime) -> Self {
        let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut days = since.as_secs() / SECONDS_OF_A_DAY;
        let is_leap = |year: u64| {
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
        };
        let mut year = 1970;
        loop {
            let of_the_year = if is_leap(year) { 366 } else { 365 };
            if days < of_the_year {
                break;
            }
            days -= of_the_year;
            year += 1;
        }
        let february = if is_leap(year) { 29 } else { 28 };
        let mut month = 1;
        for of_the_month in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
            if days < of_the_month {
                break;
            }
            days -= of_the_month;
            month += 1;
        }
        Self { year, month }
    }
}

/// As in `2026-12 1234567`: the month, and its bytes.
impl fmt::Display for Counted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Month { year, month } = self.month;
        writeln!(f, "{year}-{month:02} {}", self.bytes)
    }
}

/// Text that is no traffic of a month.
#[derive(Debug)]
struct NotACount;

impl FromStr for Counted {
    type Err = NotACount;

    fn from_str(text: &str) -> Result<Self, NotACount> {
        let (month, bytes) = text.trim_end().split_once(' ').ok_or(NotACount)?;
        let (year, month) = month.split_once('-').ok_or(NotACount)?;
        let number = |text: &str| text.parse().map_err(|_| NotACount);
        let month = number(month)?;
        if !(1..=12).contains(&month) {
            return Err(NotACount);
        }
        Ok(Self {
            month: Month {
                year: number(year)?,
                month,
            },
            bytes: number(bytes)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// The first second of a day, counted from 1970.
    fn day(days: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(days * SECONDS_OF_A_DAY)
    }

    #[test]
    fn a_month_is_that_of_the_calendar() {
        let months = [
            (day(0), 1970, 1),
            (day(1) - Duration::from_secs(1), 1970, 1),
            // 29 February and 1 March 2024, 28 February and 1 March 2100.
            (day(19_782), 2024, 2),
            (day(19_783), 2024, 3),
            (day(47_540), 2100, 2),
            (day(47_541), 2100, 3),
            // The last and the first day of a year.
            (day(20_818), 2026, 12),
            (day(20_819), 2027, 1),
        ];
        for (at, year, month) in months {
            assert_eq!(Month::of(at), Month { year, month });
        }
    }

    #[test]
    fn a_month_that_is_used_up_has_no_more_until_the_next_one() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("traffic");
        let mut traffic = Traffic::continued(file, Some(2_500), day(20_818)).unwrap();

        let passed = (0..10).take_while(|_| traffic.spend(1_000)).count();

        assert_eq!(passed, 3);
        assert_eq!(traffic.of_this_month(), 3_084);
        traffic.look_at_the_calendar(day(20_818));
        assert!(traffic.is_used_up());
        traffic.look_at_the_calendar(day(20_819));
        assert!(traffic.spend(1_000));
    }

    #[test]
    fn a_clock_that_is_behind_does_not_have_the_month_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("traffic");
        let continued = |now| Traffic::continued(file.clone(), Some(2_500), now).unwrap();
        let mut traffic = continued(day(20_818));
        while traffic.spend(1_000) {}
        traffic.news().unwrap().write().unwrap();

        // The machine is started again, and has not asked for the time yet.
        let mut traffic = continued(day(0));
        assert!(traffic.is_used_up());
        traffic.look_at_the_calendar(day(20_818));
        assert_eq!(traffic.of_this_month(), 3_084);
        assert_eq!(continued(day(20_818)).of_this_month(), 3_084);

        traffic.look_at_the_calendar(day(20_819));
        assert_eq!(traffic.of_this_month(), 0);
    }

    #[test]
    fn a_server_that_is_started_anew_goes_on_counting() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("traffic");
        let continued = |now| Traffic::continued(file.clone(), None, now);
        let mut traffic = continued(day(20_818)).unwrap();
        traffic.spend(1_000);
        let page = traffic.news().unwrap();
        page.write().unwrap();
        traffic.is_written(&page);
        assert!(traffic.news().is_none());

        assert_eq!(continued(day(20_818)).unwrap().of_this_month(), 1_028);
        assert_eq!(continued(day(20_819)).unwrap().of_this_month(), 0);

        for text in ["a lot", "2026-13 5", "2026-00 5"] {
            std::fs::write(&file, text).unwrap();
            let refused = continued(day(20_818));
            assert!(
                matches!(refused, Err(LedgerError::NotUnderstood(_))),
                "{text}"
            );
        }
    }
}
