//! The graphics card of Linux, as NVENC encodes on it: a context of CUDA,
//! which this encoder makes and a capturer copies the screen into
//! (ADR 0031, ADR 0036).

#![allow(
    unsafe_code,
    reason = "every function in this module loads the CUDA driver or calls into it"
)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::fmt;
use std::ptr;
use std::sync::{Arc, OnceLock};

use cast_frame::{GpuDevice, GpuPicture};

use super::api;
use super::session::CardResource;

type CuResult = c_int;
type CuContext = *mut c_void;

/// `CU_CTX_SCHED_BLOCKING_SYNC`: a thread that waits for the card sleeps,
/// as FFmpeg made its contexts.
const BLOCKING_SYNC: c_uint = 4;

/// The graphics card through CUDA. Clones share one context, which goes
/// when the last of them, and the last picture a capturer made in it, do.
#[derive(Clone)]
pub(crate) struct Device {
    context: Arc<Context>,
}

impl Device {
    /// The type of device NVENC is opened on.
    pub(super) const TYPE: u32 = api::DEVICE_TYPE_CUDA;

    /// Makes a context of CUDA on the first card. It is current on no
    /// thread: whoever uses it makes it current, as the capturer does.
    pub(crate) fn open() -> Result<Self, DeviceError> {
        let driver = Driver::get()?;
        // SAFETY: initializes the driver, which may be done any number of
        // times.
        driver.check("initializing CUDA", unsafe { (driver.init)(0) })?;
        let mut device = 0;
        // SAFETY: writes the first card's number where it is asked.
        driver.check("finding the graphics card", unsafe {
            (driver.device_get)(&raw mut device, 0)
        })?;
        let mut context = ptr::null_mut();
        // SAFETY: makes a context on that card, written where it is asked,
        // and current on this thread.
        driver.check("making a context of CUDA", unsafe {
            (driver.context_create)(&raw mut context, BLOCKING_SYNC, device)
        })?;
        let context = Context {
            raw: context.expose_provenance(),
            driver,
        };
        let mut popped = ptr::null_mut();
        // SAFETY: takes the context just made off this thread again.
        context.driver.check("letting go of the context", unsafe {
            (context.driver.context_pop)(&raw mut popped)
        })?;
        Ok(Self {
            context: Arc::new(context),
        })
    }

    /// The device as a capturer is given it: the context, and what keeps
    /// it.
    pub(crate) fn gpu_device(&self) -> GpuDevice {
        let owner: Arc<dyn Send + Sync> = self.context.clone();
        GpuDevice::new(self.context.raw, owner)
    }

    /// Whether `picture` is in memory of this card's context.
    pub(crate) fn holds(&self, picture: &GpuPicture) -> bool {
        picture.device().context() == self.context.raw
    }

    /// The context, as NVENC is opened on it.
    pub(super) fn handle(&self) -> *mut c_void {
        ptr::with_exposed_provenance_mut(self.context.raw)
    }

    /// Makes the context current on this thread until what this returns
    /// is dropped, as NVENC's calls on it want it: without it, the driver's
    /// own threads fail once another session closes, as FFmpeg's encoders
    /// never let them.
    pub(super) fn current(&self) -> Current {
        // SAFETY: the context lives as long as `self`; making it current
        // affects this thread alone, and is undone when the guard goes.
        let pushed = unsafe { (self.context.driver.context_push)(self.handle()) };
        if let Err(failure) = self
            .context
            .driver
            .check("making the context current", pushed)
        {
            tracing::warn!(%failure, "the context of the card could not be made current");
        }
        Current {
            context: (pushed == 0).then(|| Arc::clone(&self.context)),
        }
    }

    /// What NVENC registers to read `picture`: memory of CUDA, rows of
    /// red, green, blue and a byte of nothing, which NVENC calls ABGR, a
    /// word of four with red in its lowest byte.
    pub(super) fn resource_of(picture: &GpuPicture) -> Option<CardResource> {
        let pointer = usize::try_from(picture.address()).ok()?;
        Some(CardResource {
            kind: api::RESOURCE_TYPE_CUDA_DEVICE_POINTER,
            resource: ptr::with_exposed_provenance_mut(pointer),
            pitch: u32::try_from(picture.pitch()).ok()?,
            format: api::BUFFER_FORMAT_ABGR,
        })
    }
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("context", &format_args!("{:#x}", self.context.raw))
            .finish()
    }
}

/// The context of a device, current on this thread while this lives.
pub(super) struct Current {
    /// The context made current, if it could be.
    context: Option<Arc<Context>>,
}

impl Drop for Current {
    fn drop(&mut self) {
        let Some(context) = &self.context else {
            return;
        };
        let driver = &context.driver;
        let mut popped = ptr::null_mut();
        // SAFETY: takes off this thread the context `current` made current
        // on it.
        let status = unsafe { (driver.context_pop)(&raw mut popped) };
        if let Err(failure) = driver.check("letting go of the context", status) {
            tracing::warn!(%failure, "the context of the card stayed current");
        }
    }
}

/// A context of CUDA, destroyed when this goes.
struct Context {
    /// The context (`CUcontext`), as a number.
    raw: usize,
    driver: &'static Driver,
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the context was made by this driver and nothing holds it
        // any more: every device and picture of it kept this alive.
        let destroyed =
            unsafe { (self.driver.context_destroy)(ptr::with_exposed_provenance_mut(self.raw)) };
        if let Err(failure) = self.driver.check("destroying the context", destroyed) {
            tracing::warn!(%failure, "a context of CUDA could not be destroyed");
        }
    }
}

/// The functions of the CUDA driver that are called, and the library that
/// holds them, which is never unloaded: NVENC's own threads go on using it
/// after a session closes.
struct Driver {
    init: unsafe extern "C" fn(c_uint) -> CuResult,
    device_get: unsafe extern "C" fn(*mut c_int, c_int) -> CuResult,
    context_create: unsafe extern "C" fn(*mut CuContext, c_uint, c_int) -> CuResult,
    context_push: unsafe extern "C" fn(CuContext) -> CuResult,
    context_pop: unsafe extern "C" fn(*mut CuContext) -> CuResult,
    context_destroy: unsafe extern "C" fn(CuContext) -> CuResult,
    error_name: unsafe extern "C" fn(CuResult, *mut *const c_char) -> CuResult,
    /// What the functions are in: unloaded last.
    _library: libloading::Library,
}

// SAFETY: the driver's functions may be called from any thread, and the
// table does not change once it is loaded.
unsafe impl Send for Driver {}
// SAFETY: as above.
unsafe impl Sync for Driver {}

impl Driver {
    /// The driver, loaded the first time it is asked for. A machine
    /// without it is asked once.
    fn get() -> Result<&'static Self, DeviceError> {
        static LOADED: OnceLock<Result<Driver, DeviceError>> = OnceLock::new();
        LOADED
            .get_or_init(Self::load)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn load() -> Result<Self, DeviceError> {
        const NAME: &str = "libcuda.so.1";
        // SAFETY: loading the driver of the card runs its initialization,
        // which asks nothing of its caller.
        let library =
            unsafe { libloading::Library::new(NAME) }.map_err(|failure| DeviceError::Library {
                name: NAME,
                failure: failure.to_string(),
            })?;
        /// Looks `name` up in the library, as a function of the type it is
        /// assigned to.
        macro_rules! function {
            ($name:literal) => {{
                // SAFETY: the name is that of a function of the CUDA driver
                // with the signature of the field it fills, as `cuda.h`
                // declares it.
                let symbol = unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|_| DeviceError::Missing($name))?;
                *symbol
            }};
        }
        Ok(Self {
            init: function!("cuInit"),
            device_get: function!("cuDeviceGet"),
            context_create: function!("cuCtxCreate_v2"),
            context_push: function!("cuCtxPushCurrent_v2"),
            context_pop: function!("cuCtxPopCurrent_v2"),
            context_destroy: function!("cuCtxDestroy_v2"),
            error_name: function!("cuGetErrorName"),
            _library: library,
        })
    }

    /// Turns what a call returned into a result.
    fn check(&self, doing: &'static str, code: CuResult) -> Result<(), DeviceError> {
        if code == 0 {
            return Ok(());
        }
        let mut name = ptr::null();
        // SAFETY: asks for the name of a code, which the driver keeps for
        // as long as it is loaded; null when it has none.
        unsafe { (self.error_name)(code, &raw mut name) };
        let name = if name.is_null() {
            String::new()
        } else {
            // SAFETY: the driver hands out a string that ends with a zero.
            unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned()
        };
        Err(DeviceError::Cuda { doing, code, name })
    }
}

/// A picture on the card of `device` that holds `rgbx`: `height` rows of
/// `width` pixels, four bytes each, one row after the other. What a
/// capturer would have copied there, for the tests of the encoder.
#[cfg(test)]
pub(super) fn uploaded(device: &Device, width: usize, height: usize, rgbx: &[u8]) -> GpuPicture {
    /// `CUDA_MEMCPY2D`.
    #[repr(C)]
    struct Copy2d {
        src_x_in_bytes: usize,
        src_y: usize,
        src_memory_type: c_uint,
        src_host: *const c_void,
        src_device: u64,
        src_array: *mut c_void,
        src_pitch: usize,
        dst_x_in_bytes: usize,
        dst_y: usize,
        dst_memory_type: c_uint,
        dst_host: *mut c_void,
        dst_device: u64,
        dst_array: *mut c_void,
        dst_pitch: usize,
        width_in_bytes: usize,
        height: usize,
    }
    /// Memory of the card, freed when this goes.
    struct Memory {
        address: u64,
        free: unsafe extern "C" fn(u64) -> CuResult,
    }
    impl Drop for Memory {
        fn drop(&mut self) {
            // SAFETY: the memory was allocated below and is freed once.
            unsafe { (self.free)(self.address) };
        }
    }
    // SAFETY: memory of the card may be freed from any thread.
    unsafe impl Send for Memory {}
    // SAFETY: as above.
    unsafe impl Sync for Memory {}

    static LIBRARY: OnceLock<libloading::Library> = OnceLock::new();
    // SAFETY: as in `Driver::load`; kept for good, as the driver is.
    let library =
        LIBRARY.get_or_init(|| unsafe { libloading::Library::new("libcuda.so.1") }.unwrap());
    // SAFETY: the functions of the driver, with the signatures `cuda.h`
    // gives them.
    let (push, pop, allocate, copy, free) = unsafe {
        (
            *library
                .get::<unsafe extern "C" fn(CuContext) -> CuResult>(b"cuCtxPushCurrent_v2\0")
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(*mut CuContext) -> CuResult>(b"cuCtxPopCurrent_v2\0")
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(*mut u64, *mut usize, usize, usize, c_uint) -> CuResult>(
                    b"cuMemAllocPitch_v2\0",
                )
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(*const Copy2d) -> CuResult>(b"cuMemcpy2D_v2\0")
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(u64) -> CuResult>(b"cuMemFree_v2\0")
                .unwrap(),
        )
    };
    let row = width * 4;
    let (mut address, mut pitch) = (0, 0);
    // SAFETY: the context lives; it is current on this thread from here to
    // the pop, for the memory to be of it and the copy to reach it.
    unsafe {
        assert_eq!(push(device.handle()), 0);
        assert_eq!(
            allocate(&raw mut address, &raw mut pitch, row, height, 16),
            0
        );
        let copy_in = Copy2d {
            src_x_in_bytes: 0,
            src_y: 0,
            src_memory_type: 1,
            src_host: rgbx.as_ptr().cast(),
            src_device: 0,
            src_array: ptr::null_mut(),
            src_pitch: row,
            dst_x_in_bytes: 0,
            dst_y: 0,
            dst_memory_type: 2,
            dst_host: ptr::null_mut(),
            dst_device: address,
            dst_array: ptr::null_mut(),
            dst_pitch: pitch,
            width_in_bytes: row,
            height,
        };
        assert_eq!(copy(&raw const copy_in), 0);
        let mut popped = ptr::null_mut();
        assert_eq!(pop(&raw mut popped), 0);
    }
    let memory = Memory { address, free };
    GpuPicture::new(device.gpu_device(), address, pitch, Box::new(memory))
}

/// Why the card could not be opened.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum DeviceError {
    /// The driver's library could not be loaded: the machine has no
    /// NVIDIA driver.
    #[error("{name} could not be loaded: {failure}")]
    Library {
        /// The library's name.
        name: &'static str,
        /// What the system said.
        failure: String,
    },
    /// The library lacks a function every version has.
    #[error("the CUDA driver has no {0}")]
    Missing(&'static str),
    /// A call failed.
    #[error("{doing} failed: {name} ({code})")]
    Cuda {
        /// What was being done.
        doing: &'static str,
        /// The driver's code.
        code: CuResult,
        /// Its name for it.
        name: String,
    },
}
