//! What a program asks of Windows so that an encoder is served on time.
//!
//! An encoder of a card is waited for by its driver, and Intel's waits by
//! sleeping. Windows ends a sleep at a tick of its timer, every 15.6 ms
//! unless a program asks for more, so that a frame that takes 6 ms took 30.
//! And a program that Windows takes to be in the background may be run
//! slowly, to save power, or have its wish for a finer timer ignored
//! (ADR 0068).

#![allow(
    unsafe_code,
    reason = "every function in this module asks Windows for something"
)]

use std::ffi::c_void;

use windows::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};

use super::call::{CallError, called};

/// How often the timer ticks while a stream runs, in milliseconds: as often
/// as this way of asking for it can say.
const TICK: u32 = 1;

/// Has the timer of Windows tick often for as long as it lives. That costs
/// power, so it lives as long as a stream.
#[derive(Debug)]
pub(super) struct FineTimer(());

impl FineTimer {
    /// Asks for it. None where Windows does not grant it: the stream is
    /// then slower, and no worse.
    pub(super) fn start() -> Option<Self> {
        // SAFETY: a call without conditions. What it asks for is taken back
        // when this is dropped.
        let answer = unsafe { timeBeginPeriod(TICK) };
        if answer == TIMERR_NOERROR {
            return Some(Self(()));
        }
        tracing::warn!(answer, "Windows grants no finer timer: frames come late");
        None
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        // SAFETY: takes back what `start` asked for, once.
        let _ = unsafe { timeEndPeriod(TICK) };
    }
}

/// Has Windows run this program at full speed and heed its timer, even if
/// it takes it to be in the background. For as long as it runs: a program that waits costs
/// no more for it.
pub(super) fn run_at_full_speed() {
    let speed = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
    // Windows 10 does not know of the timer, and there heeds it anyway.
    let answer = never_throttle(speed | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION)
        .or_else(|_| never_throttle(speed));
    if let Err(failure) = answer {
        tracing::info!(%failure, "Windows may run this program slowly to save power");
    }
}

/// Takes the ways to save power that `ways` names out of the hands of
/// Windows, and uses none of them on this program.
fn never_throttle(ways: u32) -> Result<(), CallError> {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: ways,
        StateMask: 0,
    };
    let len = u32::try_from(size_of_val(&state)).unwrap_or(u32::MAX);
    // SAFETY: the handle is that of this process and needs no closing; the
    // state is of the type that goes with this question, as long as is
    // said, and lives through the call.
    called("SetProcessInformation(ProcessPowerThrottling)", unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast::<c_void>(),
            len,
        )
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn windows_takes_this_program_out_of_its_ways_to_save_power() {
        never_throttle(PROCESS_POWER_THROTTLING_EXECUTION_SPEED).unwrap();
    }

    #[test]
    fn a_wait_is_short_while_a_stream_runs() {
        run_at_full_speed();
        let _timer = FineTimer::start().unwrap();
        // Waits with a timeout, which goes by the timer; a sleep of Rust's
        // has a timer of its own. By the median: a wait may begin just
        // before a tick, and a machine that is busy makes some longer.
        let (_never, waits) = std::sync::mpsc::channel::<()>();
        let mut took: Vec<Duration> = (0..51)
            .map(|_| {
                let started = Instant::now();
                let _ = waits.recv_timeout(Duration::from_millis(1));
                started.elapsed()
            })
            .collect();
        took.sort();
        let median = took[25];

        assert!(median < Duration::from_millis(8), "{median:?}");
    }
}
