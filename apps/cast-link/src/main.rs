//! NiquinCast link: stands between a client and its host as a link with a
//! chosen rate, delay, variation of the delay and loss, so that a stream
//! can be tried over a network worse than the one there is.
//!
//! The client connects to this program instead of to the host, with the
//! host's fingerprint, and the host sees this program as its client.

use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroU64};
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use cast_core::app;
use cast_impair::{Conditions, Jitter, Link, Loss, Relay};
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

    /// Seconds after the link starts, and the megabits per second it
    /// carries each way from then on, as `10=2.5`: a link that gets
    /// narrower or wider while a stream crosses it. May be given more
    /// than once.
    #[arg(long, value_name = "SECONDS=MBIT", value_parser = change_of_rate)]
    rate_at: Vec<ChangeOfRate>,

    /// Milliseconds a datagram takes each way once the link has taken it.
    #[arg(long, value_name = "MS", default_value_t = 0)]
    delay: u64,

    /// Kilobytes that may wait each way while the link is busy. What does
    /// not fit is dropped.
    #[arg(long, value_name = "KB", default_value_t = 128)]
    queue: usize,

    /// Milliseconds more than `--delay` that a datagram may take, each way:
    /// each takes less, by an amount fixed by its place, the same every
    /// run.
    #[arg(long, value_name = "MS")]
    jitter: Option<u64>,

    /// Let a datagram that `--jitter` delays less overtake one sent before
    /// it, as on a real path. Without it, each waits for those before it.
    #[arg(long, requires = "jitter")]
    reorder: bool,

    /// Lose one datagram in this many of those the host sends, always at
    /// the same places.
    #[arg(long, value_name = "N")]
    lose_one_in: Option<NonZeroU64>,

    /// Lose them this many in a row, as interference does, keeping the
    /// share that `--lose-one-in` gives.
    #[arg(long, value_name = "N", default_value = "1", requires = "lose_one_in")]
    in_bursts_of: NonZeroU64,

    /// Lose one datagram in this many of those the client sends, its
    /// requests and acknowledgements, always at the same places, counted
    /// apart from those of the host.
    #[arg(long, value_name = "N")]
    lose_one_in_to_host: Option<NonZeroU64>,

    /// Lose them this many in a row, keeping the share that
    /// `--lose-one-in-to-host` gives.
    #[arg(
        long,
        value_name = "N",
        default_value = "1",
        requires = "lose_one_in_to_host"
    )]
    in_bursts_of_to_host: NonZeroU64,

    /// Lose at places that differ from one period of the loss to the
    /// next, the same every run, instead of at its end: a stream that
    /// sends each message in the same number of datagrams then loses
    /// different ones of each.
    #[arg(long)]
    scatter_losses: bool,
}

impl Cli {
    fn link(&self) -> Link {
        let loss = |one_in: Option<NonZeroU64>, in_bursts_of| {
            one_in.map(|one_in| Loss {
                one_in,
                in_bursts_of,
                scattered: self.scatter_losses,
            })
        };
        Link {
            conditions: Conditions {
                bytes_per_second: self.rate,
                delay: Duration::from_millis(self.delay),
                queue_bytes: self.queue.saturating_mul(KILOBYTE),
                loss: loss(self.lose_one_in, self.in_bursts_of),
            },
            loss_to_host: loss(self.lose_one_in_to_host, self.in_bursts_of_to_host),
            jitter: self.jitter.map(|jitter| Jitter {
                up_to: Duration::from_millis(jitter),
                reorders: self.reorder,
            }),
        }
    }
}

/// When a link changes its rate, and to what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChangeOfRate {
    /// After how long from the start of the link.
    after: Duration,
    /// Bytes per second from then on.
    bytes_per_second: NonZeroU32,
}

/// Reads a change of rate, as `SECONDS=MBIT`.
fn change_of_rate(text: &str) -> Result<ChangeOfRate, String> {
    let (seconds, rate) = text.split_once('=').ok_or("not SECONDS=MBIT")?;
    let seconds: f64 = seconds
        .parse()
        .map_err(|_| "the seconds are not a number")?;
    let after = Duration::try_from_secs_f64(seconds).map_err(|_| "not a time from the start")?;
    Ok(ChangeOfRate {
        after,
        bytes_per_second: megabits(rate)?,
    })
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
    let link = cli.link();
    let conditions = link.conditions;
    let relay = Relay::start(cli.listen, cli.host, link)
        .with_context(|| format!("could not relay from {} to {}", cli.listen, cli.host))?;
    change_rates(&relay, cli.rate_at.clone())?;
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
        jitter_ms = cli.jitter,
        reorder = cli.reorder,
        queue_bytes = conditions.queue_bytes,
        lose_one_in = cli.lose_one_in,
        in_bursts_of = cli.lose_one_in.map(|_| cli.in_bursts_of),
        lose_one_in_to_host = cli.lose_one_in_to_host,
        in_bursts_of_to_host = cli.lose_one_in_to_host.map(|_| cli.in_bursts_of_to_host),
        scatter_losses = cli.scatter_losses,
        "relaying: a client connects to this address, with the fingerprint of the host"
    );
    // It says what it did, once a second and at the end.
    let _ = relay.serve(&stopped);
    Ok(())
}

/// Changes the rate of the link of `relay` as `changes` say, on a thread of
/// its own that ends with the last of them, or with the process.
fn change_rates(relay: &Relay, mut changes: Vec<ChangeOfRate>) -> anyhow::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    changes.sort_by_key(|change| change.after);
    let dial = relay.dial();
    let started = Instant::now();
    thread::Builder::new()
        .name("link rate".to_owned())
        .spawn(move || {
            for change in changes {
                thread::sleep(change.after.saturating_sub(started.elapsed()));
                dial.set_rate(change.bytes_per_second);
                tracing::info!(
                    bytes_per_second = change.bytes_per_second,
                    "the link carries another rate"
                );
            }
        })
        .context("could not start the thread that changes the rate")?;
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

    const BASE: &str = "cast-link --listen 0.0.0.0:30000 --host 127.0.0.1:47800 --rate 2.4";

    fn parse(options: &str) -> Result<Link, clap::Error> {
        let line = format!("{BASE} {options}");
        Cli::try_parse_from(line.split_whitespace()).map(|cli| cli.link())
    }

    fn loss(one_in: u64, in_bursts_of: u64) -> Loss {
        Loss {
            one_in: NonZeroU64::new(one_in).unwrap(),
            in_bursts_of: NonZeroU64::new(in_bursts_of).unwrap(),
            scattered: false,
        }
    }

    #[test]
    fn a_link_loses_only_when_asked_to() {
        let clean = parse("").unwrap();
        assert_eq!((clean.conditions.loss, clean.loss_to_host), (None, None));
        assert_eq!(clean.conditions.queue_bytes, 128 * KILOBYTE);

        let lossy = parse("--lose-one-in 50 --in-bursts-of 5").unwrap();
        assert_eq!(lossy.conditions.loss, Some(loss(50, 5)));
        assert_eq!(lossy.loss_to_host, None);

        assert!(parse("--in-bursts-of 5").is_err());
    }

    #[test]
    fn a_link_loses_on_the_way_to_the_host_apart_from_the_other() {
        let both = parse("--lose-one-in 50 --lose-one-in-to-host 20 --in-bursts-of-to-host 2");
        let both = both.unwrap();
        assert_eq!(both.conditions.loss, Some(loss(50, 1)));
        assert_eq!(both.loss_to_host, Some(loss(20, 2)));

        let to_host = parse("--lose-one-in-to-host 7").unwrap();
        assert_eq!(to_host.loss_to_host, Some(loss(7, 1)));
        assert!(parse("--in-bursts-of-to-host 2").is_err());
    }

    #[test]
    fn losses_are_scattered_only_when_asked_to() {
        let both = parse("--lose-one-in 50 --lose-one-in-to-host 20 --scatter-losses").unwrap();
        let scattered = |loss: Loss| Loss {
            scattered: true,
            ..loss
        };
        assert_eq!(both.conditions.loss, Some(scattered(loss(50, 1))));
        assert_eq!(both.loss_to_host, Some(scattered(loss(20, 1))));

        let regular = parse("--lose-one-in 50").unwrap();
        assert_eq!(regular.conditions.loss, Some(loss(50, 1)));
    }

    #[test]
    fn a_link_changes_its_rate_at_the_times_it_is_given() {
        let line = format!("{BASE} --rate-at 10=20 --rate-at 2.5=1");
        let cli = Cli::try_parse_from(line.split_whitespace()).unwrap();

        assert_eq!(
            cli.rate_at,
            vec![
                ChangeOfRate {
                    after: Duration::from_secs(10),
                    bytes_per_second: megabits("20").unwrap(),
                },
                ChangeOfRate {
                    after: Duration::from_millis(2_500),
                    bytes_per_second: megabits("1").unwrap(),
                },
            ]
        );
        assert!(change_of_rate("10").is_err());
        assert!(change_of_rate("-1=2").is_err());
        assert!(change_of_rate("1=0").is_err());
        assert!(change_of_rate("soon=2").is_err());
    }

    #[test]
    fn a_delay_varies_only_when_asked_to() {
        assert_eq!(parse("--delay 20").unwrap().jitter, None);

        let in_order = parse("--delay 20 --jitter 15").unwrap();
        assert_eq!(in_order.conditions.delay, Duration::from_millis(20));
        let up_to = Duration::from_millis(15);
        assert_eq!(
            in_order.jitter,
            Some(Jitter {
                up_to,
                reorders: false
            })
        );

        let reordered = parse("--jitter 15 --reorder").unwrap();
        assert_eq!(
            reordered.jitter,
            Some(Jitter {
                up_to,
                reorders: true
            })
        );
        assert!(parse("--reorder").is_err());
    }
}
