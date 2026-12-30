//! How a stream goes from one machine to the other, for whoever shows that to
//! a user (ADR 0080).

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// By which way a stream goes at the moment, and how long that is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Going {
    /// The way.
    pub by: By,
    /// What it takes there and back.
    pub round_trip: Duration,
    /// Whether the other machine was told not to look for a direct path,
    /// while this one would.
    pub is_path_declined: bool,
}

/// A way from one machine to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum By {
    /// The one that the address leads by, which the client was given.
    #[default]
    Address,
    /// The one that the two found between their public addresses.
    DirectPath,
    /// Through the server of the user, which carries it.
    Server,
}

impl Going {
    /// The least that a way takes there and back for a shorter one to be
    /// worth looking for. Between two machines of one house it is some
    /// milliseconds; what goes round by somewhere else takes tens.
    pub const FAR: Duration = Duration::from_millis(10);

    /// Whether it might go a shorter way if the other machine looked for one
    /// too.
    #[must_use]
    pub fn misses_a_path(&self) -> bool {
        self.is_path_declined && self.by != By::DirectPath && self.round_trip >= Self::FAR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_missed_where_the_other_side_wants_none_and_the_way_is_long() {
        let far = Going {
            by: By::Address,
            round_trip: Duration::from_millis(150),
            is_path_declined: true,
        };

        assert!(far.misses_a_path());
        for enough in [
            Going {
                by: By::DirectPath,
                ..far
            },
            Going {
                round_trip: Duration::from_millis(3),
                ..far
            },
            Going {
                is_path_declined: false,
                ..far
            },
        ] {
            assert!(!enough.misses_a_path(), "{enough:?}");
        }
    }
}
