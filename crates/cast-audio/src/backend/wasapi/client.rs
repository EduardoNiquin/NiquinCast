//! Streams of WASAPI: what opening one for listening and one for playing
//! have in common.

use windows::Win32::Media::Audio::{IAudioClient, IMMDevice};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::dating::KEPT;
use super::failed::{CallFailed, failed};

/// The steps that WASAPI counts time in, in a millisecond.
const STEPS_PER_MILLI: u32 = 10_000;

/// A stream on `device` that is yet to be initialized.
#[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
pub(super) fn client_of(device: &IMMDevice) -> Result<IAudioClient, CallFailed> {
    // SAFETY: a call on an output that is alive, without parameters.
    unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(failed("IMMDevice::Activate"))
}

/// How much sound a stream is asked to hold, in the steps of WASAPI.
///
/// The documentation wants none asked for where events say when there is
/// sound. Windows then holds a period or two, which a thread that is late
/// loses. It takes the request all the same, as OBS Studio has made it for
/// years, and more room adds no delay.
pub(super) fn kept() -> i64 {
    let millis = i64::try_from(KEPT.as_millis()).unwrap_or(i64::MAX);
    millis.saturating_mul(STEPS_PER_MILLI.into())
}

/// How often Windows hands on what plays, in milliseconds, for the log.
#[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
pub(super) fn period_of(client: &IAudioClient) -> Option<f64> {
    let mut steps = 0;
    // SAFETY: a call on an object that is alive, with a place to write to
    // that outlives it.
    unsafe { client.GetDevicePeriod(Some(&raw mut steps), None) }.ok()?;
    let steps = u32::try_from(steps).ok()?;
    Some(f64::from(steps) / f64::from(STEPS_PER_MILLI))
}
