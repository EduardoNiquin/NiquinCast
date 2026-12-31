//! Media Foundation's library, loaded once, when an encoder is first looked
//! for, and kept for as long as the program runs.
//!
//! Not every Windows has it: the editions for Europe and Korea without a
//! media player and Windows Server leave it out until it is asked for. A
//! program that names it among the libraries it needs does not start there
//! at all, so its functions are looked up here instead of being linked.

#![allow(
    unsafe_code,
    reason = "every function in this module loads the library or calls into it"
)]

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;

use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library as Loaded};
use windows::Win32::Foundation::{E_POINTER, LUID};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample,
    MF_VERSION, MFMediaType_Video, MFSTARTUP_LITE, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_REGISTER_TYPE_INFO, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{CoIncrementMTAUsage, CoTaskMemFree};
use windows::core::{BOOL, GUID, HRESULT, Interface};

use super::call::{CallError, called};

const NAME: &str = "mfplat.dll";

/// Where a function leaves the object it makes.
type Made = *mut *mut c_void;

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Enumerate = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut c_void,
    *mut *mut Option<IMFActivate>,
    *mut u32,
) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(Made, u32) -> HRESULT;
type Create = unsafe extern "system" fn(Made) -> HRESULT;
type CreateMemoryBuffer = unsafe extern "system" fn(u32, Made) -> HRESULT;
type CreateDeviceManager = unsafe extern "system" fn(*mut u32, Made) -> HRESULT;
type CreateSurfaceBuffer =
    unsafe extern "system" fn(*const GUID, *mut c_void, u32, BOOL, Made) -> HRESULT;

/// The functions of Media Foundation that are called, of a library that has
/// been started.
#[derive(Debug)]
pub(super) struct Library {
    enumerate: Enumerate,
    create_attributes: CreateAttributes,
    create_media_type: Create,
    create_sample: Create,
    create_memory_buffer: CreateMemoryBuffer,
    create_device_manager: CreateDeviceManager,
    create_surface_buffer: CreateSurfaceBuffer,
    /// What the functions are in, never unloaded.
    _loaded: Loaded,
}

impl Library {
    /// The library, loaded and started the first time it is asked for.
    pub(super) fn get() -> Result<&'static Self, LoadError> {
        static LOADED: OnceLock<Result<Library, LoadError>> = OnceLock::new();
        LOADED
            .get_or_init(|| Self::load(NAME))
            .as_ref()
            .map_err(Clone::clone)
    }

    /// Loads the library `name` and starts it. It is never shut down: that
    /// is the end of the process.
    fn load(name: &'static str) -> Result<Self, LoadError> {
        // SAFETY: loading a library of the system's, from where the system
        // keeps its own, runs its initialization, which asks nothing of its
        // caller.
        let loaded = unsafe { Loaded::load_with_flags(name, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|failure| LoadError::Library {
                name,
                failure: failure.to_string(),
            })?;
        // SAFETY: each is a function of the library with the signature that
        // `mfapi.h` declares for it.
        let (start, library) = unsafe {
            (
                function::<Startup>(&loaded, "MFStartup")?,
                Self {
                    enumerate: function(&loaded, "MFTEnum2")?,
                    create_attributes: function(&loaded, "MFCreateAttributes")?,
                    create_media_type: function(&loaded, "MFCreateMediaType")?,
                    create_sample: function(&loaded, "MFCreateSample")?,
                    create_memory_buffer: function(&loaded, "MFCreateMemoryBuffer")?,
                    create_device_manager: function(&loaded, "MFCreateDXGIDeviceManager")?,
                    create_surface_buffer: function(&loaded, "MFCreateDXGISurfaceBuffer")?,
                    _loaded: loaded,
                },
            )
        };
        // The encoders are objects of COM. This keeps the apartment that
        // any thread is in that asked for none, so that one made on a thread
        // is used on another, whether or not the first one still runs.
        // SAFETY: a call without conditions. What it returns would undo it.
        called("CoIncrementMTAUsage", unsafe { CoIncrementMTAUsage() })
            .map_err(LoadError::Start)?;
        // SAFETY: a function of the library, given the version these
        // declarations are of. Without sockets, which encoders do not use.
        let started = unsafe { start(MF_VERSION, MFSTARTUP_LITE) };
        called("MFStartup", started.ok()).map_err(LoadError::Start)?;
        Ok(library)
    }

    /// The encoders of the format `subtype` that take NV12 of the kinds
    /// `flags` name, most wanted first: those of the graphics card `adapter`
    /// if one is given, which only goes with encoders in hardware.
    pub(super) fn encoders(
        &self,
        subtype: GUID,
        flags: MFT_ENUM_FLAG,
        adapter: Option<LUID>,
    ) -> Result<Vec<IMFActivate>, CallError> {
        let attributes = adapter.map(|adapter| self.naming(adapter)).transpose()?;
        let of = |subtype| MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let (input, output) = (of(MFVideoFormat_NV12), of(subtype));
        let mut found = ptr::null_mut();
        let mut count = 0;
        // SAFETY: the types and the attributes, if any, live through the
        // call; the array and its length are written where they are asked
        // for.
        let status = unsafe {
            (self.enumerate)(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags.0.cast_unsigned(),
                &raw const input,
                &raw const output,
                attributes
                    .as_ref()
                    .map_or(ptr::null_mut(), Interface::as_raw),
                &raw mut found,
                &raw mut count,
            )
        };
        called("MFTEnum2", status.ok())?;
        if found.is_null() {
            return Ok(Vec::new());
        }
        let encoders = (0..usize::try_from(count).unwrap_or(0))
            // SAFETY: the array holds `count` references, each of which is
            // taken over once.
            .filter_map(|place| unsafe { found.add(place).read() })
            .collect();
        // SAFETY: the array is the caller's to free, with this function.
        unsafe { CoTaskMemFree(Some(found.cast_const().cast())) };
        Ok(encoders)
    }

    /// Attributes that name the graphics card `adapter` to look for
    /// encoders on.
    fn naming(&self, adapter: LUID) -> Result<IMFAttributes, CallError> {
        // SAFETY: a function of the library that makes an object of this
        // type.
        let attributes: IMFAttributes = unsafe {
            made("MFCreateAttributes", |attributes| {
                (self.create_attributes)(attributes, 1)
            })
        }?;
        let mut identifier = [0; 8];
        identifier[..4].copy_from_slice(&adapter.LowPart.to_ne_bytes());
        identifier[4..].copy_from_slice(&adapter.HighPart.to_ne_bytes());
        // SAFETY: a call on an object that is alive, which copies the bytes.
        called("SetBlob(MFT_ENUM_ADAPTER_LUID)", unsafe {
            attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &identifier)
        })?;
        Ok(attributes)
    }

    /// A description of a stream, still empty.
    pub(super) fn media_type(&self) -> Result<IMFMediaType, CallError> {
        // SAFETY: a function of the library that makes an object of this
        // type.
        unsafe { made("MFCreateMediaType", |made| (self.create_media_type)(made)) }
    }

    /// A sample that holds `buffer`, or nothing yet.
    pub(super) fn sample(&self, buffer: &IMFMediaBuffer) -> Result<IMFSample, CallError> {
        // SAFETY: a function of the library that makes an object of this
        // type.
        let sample: IMFSample =
            unsafe { made("MFCreateSample", |made| (self.create_sample)(made)) }?;
        // SAFETY: a call on an object that is alive, which takes a
        // reference to the buffer.
        called("IMFSample::AddBuffer", unsafe { sample.AddBuffer(buffer) })?;
        Ok(sample)
    }

    /// A buffer of `len` bytes in memory.
    pub(super) fn memory(&self, len: u32) -> Result<IMFMediaBuffer, CallError> {
        // SAFETY: a function of the library that makes an object of this
        // type.
        unsafe {
            made("MFCreateMemoryBuffer", |made| {
                (self.create_memory_buffer)(len, made)
            })
        }
    }

    /// A buffer that is `slice` of `texture`, which it keeps alive.
    pub(super) fn surface(
        &self,
        texture: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<IMFMediaBuffer, CallError> {
        // SAFETY: a function of the library that makes an object of this
        // type. The texture is alive, of the interface that is named, and
        // the function takes a reference of its own.
        unsafe {
            made("MFCreateDXGISurfaceBuffer", |made| {
                (self.create_surface_buffer)(
                    &ID3D11Texture2D::IID,
                    texture.as_raw(),
                    slice,
                    false.into(),
                    made,
                )
            })
        }
    }

    /// What hands `device` to an encoder.
    pub(super) fn manager_of(
        &self,
        device: &ID3D11Device,
    ) -> Result<IMFDXGIDeviceManager, CallError> {
        let mut token = 0;
        // SAFETY: a function of the library that makes an object of this
        // type, and writes a number where it is asked for.
        let manager: IMFDXGIDeviceManager = unsafe {
            made("MFCreateDXGIDeviceManager", |made| {
                (self.create_device_manager)(&raw mut token, made)
            })
        }?;
        // SAFETY: a call on an object that is alive, with the number it was
        // made with and a device that is protected for several threads, as
        // it asks for.
        called("IMFDXGIDeviceManager::ResetDevice", unsafe {
            manager.ResetDevice(device, token)
        })?;
        Ok(manager)
    }
}

/// The function `name` of `library`.
///
/// # Safety
///
/// `F` is the type of a pointer to that function.
unsafe fn function<F: Copy>(library: &Loaded, name: &'static str) -> Result<F, LoadError> {
    // SAFETY: as the caller promises.
    let found = unsafe { library.get::<F>(name.as_bytes()) };
    found
        .map(|function| *function)
        .map_err(|_| LoadError::Missing(name))
}

/// The object that `make`, the function `name`, makes.
///
/// # Safety
///
/// `make` leaves a reference to an object of the type `T` where it is told,
/// or fails.
unsafe fn made<T: Interface>(
    name: &'static str,
    make: impl FnOnce(Made) -> HRESULT,
) -> Result<T, CallError> {
    let mut object = ptr::null_mut();
    called(name, make(&raw mut object).ok())?;
    if object.is_null() {
        return called(name, Err(E_POINTER.into()));
    }
    // SAFETY: as the caller promises, and the reference is taken over once.
    Ok(unsafe { T::from_raw(object) })
}

/// Why Media Foundation could not be loaded.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum LoadError {
    /// This Windows does not have it.
    #[error("{name} could not be loaded, which some editions of Windows lack: {failure}")]
    Library {
        /// The name of the library.
        name: &'static str,
        /// What the system said.
        failure: String,
    },
    /// It is older than Windows 10.
    #[error("{NAME} has no {0}")]
    Missing(&'static str),
    /// It did not start.
    #[error("Media Foundation did not start")]
    Start(#[source] CallError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_this_windows_lacks_is_an_error_that_names_it() {
        let failure = Library::load("niquincast-has-no-such.dll").unwrap_err();

        assert!(
            matches!(failure, LoadError::Library { name, .. } if name.contains("no-such")),
            "got {failure:?}"
        );
    }
}
