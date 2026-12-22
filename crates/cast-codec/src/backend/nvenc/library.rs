//! NVENC's library, which the card's driver brings: loaded once, when an
//! encoder is first looked for, and kept for as long as the program runs.

#![allow(
    unsafe_code,
    reason = "every function in this module loads the library or calls into it"
)]

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

use super::api::{self, FunctionList, Status};

/// The name of the library on this system, if NVENC has one here.
#[cfg(target_os = "linux")]
const NAME: Option<&str> = Some("libnvidia-encode.so.1");
#[cfg(target_os = "windows")]
const NAME: Option<&str> = Some("nvEncodeAPI64.dll");
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
const NAME: Option<&str> = None;

/// `NvEncodeAPIGetMaxSupportedVersion`.
type GetMaxVersion = unsafe extern "C" fn(*mut u32) -> Status;
/// `NvEncodeAPICreateInstance`.
type CreateInstance = unsafe extern "C" fn(*mut FunctionList) -> Status;

/// The functions of NVENC's interface, as the library hands them out.
pub(super) struct Interface {
    functions: FunctionList,
    /// What the functions are in: never unloaded, as the interface is
    /// kept for as long as the program runs.
    _library: libloading::Library,
}

// SAFETY: the table holds functions of the driver, which may be called
// from any thread, and does not change once it is filled.
unsafe impl Send for Interface {}
// SAFETY: as above.
unsafe impl Sync for Interface {}

impl Interface {
    /// The interface, loaded the first time it is asked for. A machine
    /// without the library, or whose driver is older than the interface
    /// these structures are of, has none, and is asked once.
    pub(super) fn get() -> Result<&'static Self, LoadError> {
        static LOADED: OnceLock<Result<Interface, LoadError>> = OnceLock::new();
        LOADED
            .get_or_init(Self::load)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn load() -> Result<Self, LoadError> {
        let name = NAME.ok_or(LoadError::NoLibrary)?;
        // SAFETY: loading the encoder's library of the driver runs its
        // initialization, which asks nothing of its caller.
        let library =
            unsafe { libloading::Library::new(name) }.map_err(|failure| LoadError::Library {
                name,
                failure: failure.to_string(),
            })?;
        // SAFETY: both are functions of the library with the signatures
        // `nvEncodeAPI.h` declares for them.
        let (get_max_version, create_instance) = unsafe {
            let get_max_version = library
                .get::<GetMaxVersion>(b"NvEncodeAPIGetMaxSupportedVersion\0")
                .map_err(|_| LoadError::Missing("NvEncodeAPIGetMaxSupportedVersion"))?;
            let create_instance = library
                .get::<CreateInstance>(b"NvEncodeAPICreateInstance\0")
                .map_err(|_| LoadError::Missing("NvEncodeAPICreateInstance"))?;
            (*get_max_version, *create_instance)
        };

        let mut served = 0;
        // SAFETY: writes the version the driver serves where it is asked.
        let status = unsafe { get_max_version(&raw mut served) };
        // The driver says its version as major << 4 | minor.
        let (major, minor) = (served >> 4, served & 0xF);
        if status != api::SUCCESS || (major, minor) < (api::MAJOR_VERSION, api::MINOR_VERSION) {
            return Err(LoadError::TooOld { major, minor });
        }

        let mut functions: FunctionList = api::zeroed();
        functions.version = api::FUNCTION_LIST_VER;
        // SAFETY: fills a table of the layout and version the library
        // expects, which lives through the call.
        let status = unsafe { create_instance(&raw mut functions) };
        if status != api::SUCCESS {
            return Err(LoadError::Instance(status));
        }
        Ok(Self {
            functions,
            _library: library,
        })
    }

    /// The table of functions.
    pub(super) const fn functions(&self) -> &FunctionList {
        &self.functions
    }

    /// What the driver last said of what went wrong with `encoder`.
    pub(super) fn last_error(&self, encoder: *mut c_void) -> String {
        let Some(last_error) = self.functions.get_last_error_string else {
            return String::new();
        };
        // SAFETY: the encoder is one this interface opened; the driver
        // returns a string that ends with a zero, or null.
        let text = unsafe { last_error(encoder) };
        if text.is_null() {
            return String::new();
        }
        // SAFETY: as above; the string lives as long as the encoder.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Why NVENC's interface could not be loaded.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum LoadError {
    /// This system has no such library.
    #[error("NVENC has no library on this system")]
    NoLibrary,
    /// The library could not be loaded: the machine has no NVIDIA driver.
    #[error("{name} could not be loaded: {failure}")]
    Library {
        /// The library's name.
        name: &'static str,
        /// What the system said.
        failure: String,
    },
    /// The library lacks a function it exports in every version.
    #[error("the NVENC library has no {0}")]
    Missing(&'static str),
    /// The driver serves an older interface than the encoder speaks.
    #[error(
        "the driver serves NVENC's interface {major}.{minor}, older than {}.{}",
        api::MAJOR_VERSION,
        api::MINOR_VERSION
    )]
    TooOld {
        /// The newest version it serves.
        major: u32,
        /// And its minor version.
        minor: u32,
    },
    /// The driver did not hand out its functions.
    #[error("the NVENC library handed out no functions (status {0})")]
    Instance(Status),
}
