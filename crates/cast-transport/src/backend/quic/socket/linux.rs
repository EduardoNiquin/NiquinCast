//! What Linux does with the buffers of a socket, and its count of drops.
//!
//! Linux keeps for every socket a count of the datagrams it dropped, which
//! it shows in `/proc/net/udp` and `/proc/net/udp6`, in the line of the
//! socket's inode.

use std::fs;
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

/// How a user lets a socket have the buffers it asks for.
pub(super) const RAISE_THE_LIMIT: &str =
    "raise net.core.rmem_max and net.core.wmem_max with sysctl, as the README says";

/// The tables of UDP sockets, of IPv4 and IPv6.
const TABLES: [&str; 2] = ["/proc/net/udp", "/proc/net/udp6"];

/// The columns of a line of a table, counted from zero, that hold the inode
/// of the socket and what it dropped.
const INODE: usize = 9;
const DROPS: usize = 12;

/// What a buffer holds by a request, from what Linux says it holds: twice
/// what was granted, the other half for its own bookkeeping.
pub(super) fn granted(reported: usize) -> usize {
    reported / 2
}

/// The count of what one socket dropped.
#[derive(Debug)]
pub(super) struct Drops {
    /// The inode of the socket, which names it in the tables; `None` if it
    /// could not be found.
    inode: Option<u64>,
}

impl Drops {
    pub(super) fn of(socket: &UdpSocket) -> Self {
        let descriptor = format!("/proc/self/fd/{}", socket.as_raw_fd());
        let inode = match fs::metadata(descriptor) {
            Ok(metadata) => Some(metadata.ino()),
            Err(error) => {
                tracing::debug!(%error, "the inode of the socket is unknown");
                None
            }
        };
        Self { inode }
    }

    pub(super) fn count(&self) -> Option<u64> {
        let inode = self.inode?;
        TABLES
            .iter()
            .filter_map(|table| fs::read_to_string(table).ok())
            .find_map(|table| drops_in(&table, inode))
    }
}

/// What the socket of `inode` dropped, by a table of `/proc/net`.
fn drops_in(table: &str, inode: u64) -> Option<u64> {
    table.lines().skip(1).find_map(|line| {
        let columns: Vec<&str> = line.split_whitespace().collect();
        let of_this_socket = columns.get(INODE)?.parse::<u64>().ok()? == inode;
        of_this_socket.then(|| columns.get(DROPS)?.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sockets as `/proc/net/udp` shows them.
    const TABLE: &str = "   \
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
  371: 0100007F:B07B 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 7654321 2 0000000000000000 0
  904: 00000000:14E9 00000000:0000 07 00000000:0001A400 00:00000000 00000000  1000        0 1234567 2 0000000000000000 38
";

    #[test]
    fn the_drops_of_a_socket_are_read_from_its_line() {
        assert_eq!(drops_in(TABLE, 1_234_567), Some(38));
        assert_eq!(drops_in(TABLE, 7_654_321), Some(0));
    }

    #[test]
    fn a_socket_that_is_not_in_the_table_has_no_count_there() {
        assert_eq!(drops_in(TABLE, 42), None);
    }

    #[test]
    fn a_socket_that_dropped_nothing_counts_nothing() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();

        assert_eq!(Drops::of(&socket).count(), Some(0));
    }

    #[test]
    fn what_linux_reports_is_twice_what_it_granted() {
        assert_eq!(granted(425_984), 212_992);
    }
}
