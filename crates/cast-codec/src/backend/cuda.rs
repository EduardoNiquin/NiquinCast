//! The CUDA driver, loaded when a program looks for an NVIDIA card: the
//! context that NVENC encodes in and NVDEC decodes in.
//!
//! A host's encoder makes its own, which a capturer copies the screen into
//! (ADR 0031, ADR 0036). A client's decoder is given the one of its
//! renderer, or makes its own when there is none (ADR 0060).

#![allow(
    unsafe_code,
    reason = "every function in this module loads the CUDA driver or calls into it"
)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::fmt;
use std::ptr;
use std::sync::{Arc, OnceLock};

use cast_frame::GpuDevice;
#[cfg(feature = "nvenc")]
use cast_frame::GpuPicture;

pub(super) type CuResult = c_int;
type CuContext = *mut c_void;

/// `CU_CTX_SCHED_BLOCKING_SYNC`: a thread that waits for the card sleeps,
/// as FFmpeg made its contexts.
const BLOCKING_SYNC: c_uint = 4;
/// `CU_MEMORYTYPE_HOST` and `CU_MEMORYTYPE_DEVICE`.
#[cfg(any(feature = "nvdec", test))]
pub(super) const MEMORY_HOST: c_uint = 1;
#[cfg(any(feature = "nvdec", test))]
pub(super) const MEMORY_DEVICE: c_uint = 2;

/// The graphics card through CUDA. Clones share one context, which goes
/// when the last of them, and the last picture made in it, do.
#[derive(Clone)]
pub(crate) struct Device {
    /// The context, as other stages are given it.
    shared: GpuDevice,
    driver: &'static Driver,
}

impl Device {
    /// Makes a context of CUDA on the first card. It is current on no
    /// thread: whoever uses it makes it current.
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
            shared: GpuDevice::new(context.raw, Arc::new(context)),
            driver,
        })
    }

    /// The card `shared` is a context on, which another stage made.
    #[cfg(feature = "nvdec")]
    pub(crate) fn of(shared: &GpuDevice) -> Result<Self, DeviceError> {
        Ok(Self {
            shared: shared.clone(),
            driver: Driver::get()?,
        })
    }

    /// The device as other stages are given it: the context, and what keeps
    /// it.
    pub(crate) fn gpu_device(&self) -> GpuDevice {
        self.shared.clone()
    }

    /// Whether `picture` is in memory of this card's context.
    #[cfg(feature = "nvenc")]
    pub(crate) fn holds(&self, picture: &GpuPicture) -> bool {
        picture.device().context() == self.shared.context()
    }

    /// The context (`CUcontext`).
    pub(super) fn handle(&self) -> *mut c_void {
        ptr::with_exposed_provenance_mut(self.shared.context())
    }

    /// Makes the context current on this thread until what this returns
    /// is dropped, as NVENC's calls on it want it: without it, the driver's
    /// own threads fail once another session closes, as FFmpeg's encoders
    /// never let them. NVDEC's calls need it.
    pub(super) fn current(&self) -> Current {
        // SAFETY: the context lives as long as `self`; making it current
        // affects this thread alone, and is undone when the guard goes.
        let pushed = unsafe { (self.driver.context_push)(self.handle()) };
        if let Err(failure) = self.driver.check("making the context current", pushed) {
            tracing::warn!(%failure, "the context of the card could not be made current");
        }
        Current {
            device: (pushed == 0).then(|| self.clone()),
        }
    }

    /// Turns what a call into a library of the driver's that works in
    /// contexts of CUDA returned into a result.
    #[cfg(feature = "nvdec")]
    pub(super) fn check(&self, doing: &'static str, code: CuResult) -> Result<(), DeviceError> {
        self.driver.check(doing, code)
    }

    /// Copies `rows`, which lie `pitch` bytes apart from `address` on in
    /// memory of this context, into `to`, one after the other, once the
    /// work queued before on the context is done. As many bytes of each as
    /// fill `to`.
    #[cfg(feature = "nvdec")]
    pub(super) fn read(
        &self,
        address: u64,
        pitch: usize,
        rows: usize,
        to: &mut [u8],
    ) -> Result<(), DeviceError> {
        let row = to.len().checked_div(rows).unwrap_or(0);
        let copy = Copy2d {
            src_memory_type: MEMORY_DEVICE,
            src_device: address,
            src_pitch: pitch,
            dst_memory_type: MEMORY_HOST,
            dst_host: to.as_mut_ptr().cast(),
            dst_pitch: row,
            width_in_bytes: row,
            height: rows,
            ..Copy2d::default()
        };
        let _current = self.current();
        // SAFETY: the caller names memory of this context that holds the
        // rows, and `to` has room for all of them. The description lives
        // through the call, which returns when the rows are there.
        let copied = unsafe { (self.driver.copy)(&raw const copy) };
        self.driver.check("copying a picture into memory", copied)
    }
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Device").field(&self.shared).finish()
    }
}

/// The context of a device, current on this thread while this lives.
pub(super) struct Current {
    /// The device whose context was made current, if it could be.
    device: Option<Device>,
}

impl Drop for Current {
    fn drop(&mut self) {
        let Some(Device { driver, .. }) = &self.device else {
            return;
        };
        let mut popped = ptr::null_mut();
        // SAFETY: takes off this thread the context `current` made current
        // on it.
        let status = unsafe { (driver.context_pop)(&raw mut popped) };
        if let Err(failure) = driver.check("letting go of the context", status) {
            tracing::warn!(%failure, "the context of the card stayed current");
        }
    }
}

/// `CUDA_MEMCPY2D`: a copy of rows from one place to another.
#[cfg(any(feature = "nvdec", test))]
#[repr(C)]
pub(super) struct Copy2d {
    pub(super) src_x_in_bytes: usize,
    pub(super) src_y: usize,
    pub(super) src_memory_type: c_uint,
    pub(super) src_host: *const c_void,
    pub(super) src_device: u64,
    pub(super) src_array: *mut c_void,
    pub(super) src_pitch: usize,
    pub(super) dst_x_in_bytes: usize,
    pub(super) dst_y: usize,
    pub(super) dst_memory_type: c_uint,
    pub(super) dst_host: *mut c_void,
    pub(super) dst_device: u64,
    pub(super) dst_array: *mut c_void,
    pub(super) dst_pitch: usize,
    pub(super) width_in_bytes: usize,
    pub(super) height: usize,
}

#[cfg(any(feature = "nvdec", test))]
impl Default for Copy2d {
    /// A copy of nothing from nowhere.
    fn default() -> Self {
        Self {
            src_x_in_bytes: 0,
            src_y: 0,
            src_memory_type: 0,
            src_host: ptr::null(),
            src_device: 0,
            src_array: ptr::null_mut(),
            src_pitch: 0,
            dst_x_in_bytes: 0,
            dst_y: 0,
            dst_memory_type: 0,
            dst_host: ptr::null_mut(),
            dst_device: 0,
            dst_array: ptr::null_mut(),
            dst_pitch: 0,
            width_in_bytes: 0,
            height: 0,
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
    #[cfg(feature = "nvdec")]
    copy: unsafe extern "C" fn(*const Copy2d) -> CuResult,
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
            #[cfg(feature = "nvdec")]
            copy: function!("cuMemcpy2D_v2"),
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
