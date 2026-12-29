//! The power requests of Windows, by which a program says that the machine is
//! needed, and why. `powercfg /requests` lists them.
//!
//! Windows ends them when its user sends it to sleep or closes the lid, and,
//! on a machine with Modern Standby that runs on its battery, five minutes
//! after it would have gone to sleep
//! ([Microsoft](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-powersetrequest)).

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{
    POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::core::PWSTR;

use crate::{AwakeError, Extent, Hold};

/// What Windows was asked for, until this is dropped.
pub(super) struct PowerRequest {
    /// Closed when this is dropped, which ends whatever is left of it. So it
    /// does when the program crashes.
    handle: OwnedHandle,
    asked: &'static [POWER_REQUEST_TYPE],
}

impl PowerRequest {
    pub(super) fn of(extent: Extent, why: &str) -> Result<Self, AwakeError> {
        let asked: &[_] = match extent {
            Extent::Machine => &[PowerRequestSystemRequired],
            // The one does not go without the other.
            Extent::WithItsScreen => &[PowerRequestSystemRequired, PowerRequestDisplayRequired],
        };
        let mut request = Self {
            handle: created(why).map_err(|error| AwakeError::Backend(error.into()))?,
            asked: &[],
        };
        for (number, &what) in asked.iter().enumerate() {
            request
                .set(what)
                .map_err(|error| AwakeError::Backend(error.into()))?;
            request.asked = &asked[..=number];
        }
        Ok(request)
    }

    #[allow(unsafe_code, reason = "a call of the Windows API")]
    fn set(&self, what: POWER_REQUEST_TYPE) -> windows::core::Result<()> {
        // SAFETY: the handle is that of a power request, and open.
        unsafe { PowerSetRequest(HANDLE(self.handle.as_raw_handle()), what) }
    }

    #[allow(unsafe_code, reason = "a call of the Windows API")]
    fn clear(&self, what: POWER_REQUEST_TYPE) -> windows::core::Result<()> {
        // SAFETY: as above.
        unsafe { PowerClearRequest(HANDLE(self.handle.as_raw_handle()), what) }
    }
}

impl Hold for PowerRequest {}

impl Drop for PowerRequest {
    fn drop(&mut self) {
        for &what in self.asked {
            if let Err(error) = self.clear(what) {
                tracing::debug!(%error, "Windows was not told that it may sleep");
            }
        }
    }
}

/// Makes a request that asks for nothing yet.
#[allow(unsafe_code, reason = "a call of the Windows API")]
fn created(why: &str) -> windows::core::Result<OwnedHandle> {
    let mut why: Vec<u16> = why.encode_utf16().chain([0]).collect();
    let context = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(why.as_mut_ptr()),
        },
    };
    // SAFETY: the context is of the kind that its flags say, and its text ends
    // with a zero and outlives the call, which copies it.
    let handle = unsafe { PowerCreateRequest(&raw const context) }?;
    // SAFETY: the handle is open, and nobody else has it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_takes_a_request_and_lets_go_of_it() {
        for (extent, asked) in [(Extent::Machine, 1), (Extent::WithItsScreen, 2)] {
            let request = PowerRequest::of(extent, "Alguien está aquí").unwrap();

            assert_eq!(request.asked.len(), asked);
            for &what in request.asked {
                request.clear(what).unwrap();
                // Each was set once, so there is nothing more to clear.
                assert!(request.clear(what).is_err());
                request.set(what).unwrap();
            }
        }
    }
}
