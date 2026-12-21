//! NiquinCast link: stands between a client and its host as a link with a
//! chosen rate, delay and loss, so that a stream can be tried over a
//! network worse than the one there is.
//!
//! The client connects to this program instead of to the host, with the
//! host's fingerprint, and the host sees this program as its client.

use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroU64};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Context;
use cast_core::app;
use cast_impair::{Conditions, Loss, Relay};
use clap::Parser;

/// Bytes in the kilobyte of `--queue`.
const KILOBYTE: usize = 1_024;

/// Stands between a NiquinCast client and its host as a link that is as
/// slow, distant and lossy as chosen.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Address and UDP port the client connects to instead of the host's:
    /// `0.0.0.0:30000` takes clients from the network.
    #[arg(long)]
    listen: SocketAddr,

    /// Address and UDP port of the host, as `ip:port`.
    #[arg(long)]
    host: SocketAddr,

    /// Megabits per second the link carries each way, as `2.4` or `20`.
    #[arg(long, value_name = "MBIT", value_parser = megabits)]
    rate: NonZeroU32,

    /// Milliseconds a datagram takes each way once the link has taken it.
    #[arg(long, value_name = "MS", default_value_t = 0)]
    delay: u64,

    /// Kilobytes that may wait each way while the link is busy. What does
    /// not fit is dropped.
    #[arg(long, value_name = "KB", default_value_t = 128)]
    queue: usize,

    /// Lose one datagram in this many of those the host sends, always at
    /// the same places. What the client sends is never lost.
    #[arg(long, value_name = "N")]
    lose_one_in: Option<NonZeroU64>,

    /// Lose them this many in a row, as interference does, keeping the
    /// share that `--lose-one-in` gives.
    #[arg(long, value_name = "N", default_value = "1", requires = "lose_one_in")]
    in_bursts_of: NonZeroU64,
}

impl Cli {
    fn conditions(&self) -> Conditions {
        Conditions {
            bytes_per_second: self.rate,
            delay: Duration::from_millis(self.delay),
            queue_bytes: self.queue.saturating_mul(KILOBYTE),
            loss: self.lose_one_in.map(|one_in| Loss {
                one_in,
                in_bursts_of: self.in_bursts_of,
            }),
        }
    }
}

/// Reads a number of megabits per second, as bytes per second.
fn megabits(text: &str) -> Result<NonZeroU32, String> {
    const BYTES_IN_ONE: f64 = 1e6 / 8.0;
    let megabits: f64 = text.parse().map_err(|_| "not a number")?;
    let bytes = (megabits * BYTES_IN_ONE).round();
    if !(1.0..=f64::from(u32::MAX)).contains(&bytes) {
        return Err(format!(
            "not between a byte and {} megabits per second",
            f64::from(u32::MAX) / BYTES_IN_ONE
        ));
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number in the range of `u32`, as just checked"
    )]
    let bytes = bytes as u32;
    NonZeroU32::new(bytes).ok_or_else(|| "not above zero".to_owned())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::run(env!("CARGO_PKG_NAME"), || relay(&cli))
}

/// Relays between a client and the host until the process is asked to
/// stop.
fn relay(cli: &Cli) -> anyhow::Result<()> {
    let conditions = cli.conditions();
    let relay = Relay::start(cli.listen, cli.host, conditions)
        .with_context(|| format!("could not relay from {} to {}", cli.listen, cli.host))?;
    let (stop, stopped) = mpsc::channel();
    app::on_interrupt(move || {
        // The relay has stopped already if nobody takes this.
        let _ = stop.send(());
    })?;

    tracing::info!(
        address = %relay.address(),
        host = %cli.host,
        bytes_per_second = conditions.bytes_per_second,
        delay_ms = cli.delay,
        queue_bytes = conditions.queue_bytes,
        lose_one_in = cli.lose_one_in,
        in_bursts_of = cli.lose_one_in.map(|_| cli.in_bursts_of),
        "relaying: a client connects to this address, with the fingerprint of the host"
    );
    // It says what it did, once a second and at the end.
    let _ = relay.serve(&stopped);
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_rate_is_read_in_megabits_and_kept_in_bytes() {
        assert_eq!(megabits("2.4").unwrap().get(), 300_000);
        assert_eq!(megabits("20").unwrap().get(), 2_500_000);
        assert!(megabits("0").is_err());
        assert!(megabits("-1").is_err());
        assert!(megabits("NaN").is_err());
        assert!(megabits("100000").is_err());
        assert!(megabits("fast").is_err());
    }

    #[test]
    fn a_link_loses_only_when_asked_to() {
        let parse = |line: &str| Cli::try_parse_from(line.split(' ')).map(|cli| cli.conditions());
        let base = "cast-link --listen 0.0.0.0:30000 --host 127.0.0.1:47800 --rate 2.4";

        let clean = parse(base).unwrap();
        assert_eq!(clean.loss, None);
        assert_eq!(clean.queue_bytes, 128 * KILOBYTE);

        let lossy = parse(&format!("{base} --lose-one-in 50 --in-bursts-of 5")).unwrap();
        assert_eq!(
            lossy.loss,
            Some(Loss {
                one_in: NonZeroU64::new(50).unwrap(),
                in_bursts_of: NonZeroU64::new(5).unwrap(),
            })
        );

        assert!(parse(&format!("{base} --in-bursts-of 5")).is_err());
    }
}
