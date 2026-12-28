//! The CUDA driver, loaded when a window looks for the NVIDIA card it draws
//! with: the calls that copy a picture into a texture of OpenGL or into
//! memory.

#![allow(
    unsafe_code,
    reason = "every function in this module loads the CUDA driver or calls into it"
)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::{Arc, OnceLock};

use cast_frame::GpuDevice;

type CuResult = c_int;
type CuContext = *mut c_void;
type CuStream = *mut c_void;
type CuArray = *mut c_void;
type CuResource = *mut c_void;

/// `CU_CTX_SCHED_BLOCKING_SYNC`: a thread that waits for the card sleeps.
const BLOCKING_SYNC: c_uint = 4;
/// `CU_GL_DEVICE_LIST_ALL`: every card the context of OpenGL draws with.
const EVERY_CARD: c_uint = 1;
/// `CU_GRAPHICS_REGISTER_FLAGS_WRITE_DISCARD`: CUDA fills the texture, and
/// reads nothing of what it held.
const WRITE_DISCARD: c_uint = 2;
/// `CU_MEMORYTYPE_HOST`, `CU_MEMORYTYPE_DEVICE` and `CU_MEMORYTYPE_ARRAY`.
const HOST: c_uint = 1;
const DEVICE: c_uint = 2;
const ARRAY: c_uint = 3;
/// `GL_TEXTURE_2D`.
const TEXTURE_2D: c_uint = 0x0DE1;
/// The stream of the context, in which work is done in the order it was
/// asked for, by whichever thread.
const IN_ORDER: CuStream = ptr::null_mut();

/// `CUDA_MEMCPY2D`: a copy of rows from one place to another.
#[repr(C)]
struct Copy2d {
    src_x_in_bytes: usize,
    src_y: usize,
    src_memory_type: c_uint,
    src_host: *const c_void,
    src_device: u64,
    src_array: CuArray,
    src_pitch: usize,
    dst_x_in_bytes: usize,
    dst_y: usize,
    dst_memory_type: c_uint,
    dst_host: *mut c_void,
    dst_device: u64,
    dst_array: CuArray,
    dst_pitch: usize,
    width_in_bytes: usize,
    height: usize,
}

/// Rows of bytes in memory of the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rows {
    /// Where the first one starts (`CUdeviceptr`).
    pub(super) address: u64,
    /// Bytes from the start of one to the start of the next.
    pub(super) pitch: usize,
    /// Bytes of each that count.
    pub(super) len: usize,
    pub(super) count: usize,
}

impl Rows {
    /// A copy of these rows to nowhere yet.
    const fn copy(&self) -> Copy2d {
        Copy2d {
            src_x_in_bytes: 0,
            src_y: 0,
            src_memory_type: DEVICE,
            src_host: ptr::null(),
            src_device: self.address,
            src_array: ptr::null_mut(),
            src_pitch: self.pitch,
            dst_x_in_bytes: 0,
            dst_y: 0,
            dst_memory_type: 0,
            dst_host: ptr::null_mut(),
            dst_device: 0,
            dst_array: ptr::null_mut(),
            dst_pitch: 0,
            width_in_bytes: self.len,
            height: self.count,
        }
    }
}

/// Makes a context of CUDA on the card that OpenGL draws with, whose
/// context is current on this thread.
pub(super) fn device_of_opengl() -> Result<GpuDevice, CudaError> {
    let driver = Driver::get()?;
    // SAFETY: initializes the driver, which may be done any number of times.
    driver.check("initializing CUDA", unsafe { (driver.init)(0) })?;
    let (mut found, mut card) = (0, 0);
    // SAFETY: asks for one card at most, which is written where it is asked
    // for, as is how many were.
    let asked = unsafe { (driver.cards_of_opengl)(&raw mut found, &raw mut card, 1, EVERY_CARD) };
    driver.check("finding the card that OpenGL draws with", asked)?;
    if found == 0 {
        return Err(CudaError::AnotherCard);
    }
    let mut context = ptr::null_mut();
    // SAFETY: makes a context on that card, written where it is asked for,
    // and current on this thread.
    driver.check("making a context of CUDA", unsafe {
        (driver.context_create)(&raw mut context, BLOCKING_SYNC, card)
    })?;
    let context = Context {
        raw: context.expose_provenance(),
        driver,
    };
    let mut popped = ptr::null_mut();
    // SAFETY: takes the context just made off this thread again.
    driver.check("letting go of the context", unsafe {
        (driver.context_pop)(&raw mut popped)
    })?;
    Ok(GpuDevice::new(context.raw, Arc::new(context)))
}

/// Copies `rows`, which are in memory of `device`, into `to`, one after the
/// other, once the work asked of the card before is done. `to` is as long
/// as they are together.
pub(super) fn read(device: &GpuDevice, rows: &Rows, to: &mut [u8]) -> Result<(), CudaError> {
    let driver = Driver::get()?;
    if rows.len.checked_mul(rows.count) != Some(to.len()) {
        return Err(CudaError::NoRoom);
    }
    let copy = Copy2d {
        dst_memory_type: HOST,
        dst_host: to.as_mut_ptr().cast(),
        dst_pitch: rows.len,
        ..rows.copy()
    };
    let _current = Current::on(driver, device)?;
    // SAFETY: the caller names rows in memory of this context, and `to` has
    // room for all of them, as checked. The description lives through the
    // call, which returns when they are there.
    let copied = unsafe { (driver.copy)(&raw const copy) };
    driver.check("copying a picture into memory", copied)
}

/// Textures of OpenGL that CUDA may fill, until this is dropped: they and
/// their context have to live longer.
pub(super) struct Textures<const N: usize> {
    driver: &'static Driver,
    device: GpuDevice,
    /// As CUDA knows them. Null for one that is not known yet.
    resources: [CuResource; N],
}

impl<const N: usize> Textures<N> {
    /// Lets CUDA fill `textures`, by the numbers OpenGL knows them by, from
    /// memory of `device`. Their context is current on this thread.
    pub(super) fn register(device: &GpuDevice, textures: [c_uint; N]) -> Result<Self, CudaError> {
        let driver = Driver::get()?;
        let mut registered = Self {
            driver,
            device: device.clone(),
            resources: [ptr::null_mut(); N],
        };
        let _current = Current::on(driver, device)?;
        for (resource, texture) in registered.resources.iter_mut().zip(textures) {
            // SAFETY: OpenGL is asked for the texture by its number, in the
            // context current on this thread, and refuses one it does not
            // have. The resource is written where it is asked for.
            let made = unsafe { (driver.register)(resource, texture, TEXTURE_2D, WRITE_DISCARD) };
            driver.check("letting CUDA fill a texture of OpenGL", made)?;
        }
        Ok(registered)
    }

    /// Copies each of `pictures`, in memory of `device`, into the texture in
    /// its place, which has to be as large. OpenGL draws with them after
    /// that, and whatever is asked of the context later comes later.
    pub(super) fn fill(
        &mut self,
        device: &GpuDevice,
        pictures: &[Rows; N],
    ) -> Result<(), CudaError> {
        if device.context() != self.device.context() {
            return Err(CudaError::AnotherContext);
        }
        let count = c_uint::try_from(N).map_err(|_| CudaError::NoRoom)?;
        let driver = self.driver;
        let _current = Current::on(driver, device)?;
        // SAFETY: the resources are registered in this context and are not
        // mapped: every map is undone before this returns.
        let mapped = unsafe { (driver.map)(count, self.resources.as_mut_ptr(), IN_ORDER) };
        driver.check("handing the textures to CUDA", mapped)?;
        let copied = self
            .resources
            .iter()
            .zip(pictures)
            .try_for_each(|(&resource, rows)| copy_into(driver, resource, rows));
        // SAFETY: undoes the map above, after the copies.
        let unmapped = unsafe { (driver.unmap)(count, self.resources.as_mut_ptr(), IN_ORDER) };
        copied?;
        driver.check("giving the textures back to OpenGL", unmapped)
    }
}

/// Copies `rows` into the texture that `resource` is, which is mapped in the
/// context that is current.
fn copy_into(driver: &Driver, resource: CuResource, rows: &Rows) -> Result<(), CudaError> {
    let mut array = ptr::null_mut();
    // SAFETY: the resource is mapped; its only level of its only layer is
    // written where it is asked for.
    let found = unsafe { (driver.array_of)(&raw mut array, resource, 0, 0) };
    driver.check("reaching a texture from CUDA", found)?;
    let copy = Copy2d {
        dst_memory_type: ARRAY,
        dst_array: array,
        ..rows.copy()
    };
    // SAFETY: the rows are in memory of this context. The driver refuses a
    // copy beyond the sides of the texture. The description lives through
    // the call.
    let copied = unsafe { (driver.copy)(&raw const copy) };
    driver.check("copying a picture into the window", copied)
}

impl<const N: usize> Drop for Textures<N> {
    fn drop(&mut self) {
        let Ok(_current) = Current::on(self.driver, &self.device) else {
            return;
        };
        for resource in self.resources {
            if !resource.is_null() {
                // SAFETY: the resource was registered in this context and is
                // not mapped. Its texture is still alive.
                unsafe { (self.driver.unregister)(resource) };
            }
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

/// The context of a device, current on this thread for as long as this
/// lives.
struct Current {
    driver: &'static Driver,
}

impl Current {
    fn on(driver: &'static Driver, device: &GpuDevice) -> Result<Self, CudaError> {
        // SAFETY: the context is alive: the device holds it, and whoever
        // asks holds the device. Making it current affects this thread
        // alone.
        let pushed =
            unsafe { (driver.context_push)(ptr::with_exposed_provenance_mut(device.context())) };
        driver.check("making the context current", pushed)?;
        Ok(Self { driver })
    }
}

impl Drop for Current {
    fn drop(&mut self) {
        let mut popped = ptr::null_mut();
        // SAFETY: undoes the push this guard made on this thread.
        unsafe { (self.driver.context_pop)(&raw mut popped) };
    }
}

/// The functions of the driver that are called, and the library that holds
/// them, which is never unloaded.
struct Driver {
    init: unsafe extern "C" fn(c_uint) -> CuResult,
    cards_of_opengl: unsafe extern "C" fn(*mut c_uint, *mut c_int, c_uint, c_uint) -> CuResult,
    context_create: unsafe extern "C" fn(*mut CuContext, c_uint, c_int) -> CuResult,
    context_push: unsafe extern "C" fn(CuContext) -> CuResult,
    context_pop: unsafe extern "C" fn(*mut CuContext) -> CuResult,
    context_destroy: unsafe extern "C" fn(CuContext) -> CuResult,
    register: unsafe extern "C" fn(*mut CuResource, c_uint, c_uint, c_uint) -> CuResult,
    unregister: unsafe extern "C" fn(CuResource) -> CuResult,
    map: unsafe extern "C" fn(c_uint, *mut CuResource, CuStream) -> CuResult,
    unmap: unsafe extern "C" fn(c_uint, *mut CuResource, CuStream) -> CuResult,
    array_of: unsafe extern "C" fn(*mut CuArray, CuResource, c_uint, c_uint) -> CuResult,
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
    /// The driver, loaded the first time it is asked for. A machine without
    /// it is asked once.
    fn get() -> Result<&'static Self, CudaError> {
        static LOADED: OnceLock<Result<Driver, CudaError>> = OnceLock::new();
        LOADED
            .get_or_init(Self::load)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn load() -> Result<Self, CudaError> {
        // SAFETY: loading the driver of the card runs its initialization,
        // which asks nothing of its caller.
        let library = unsafe { libloading::Library::new("libcuda.so.1") }
            .map_err(|failure| CudaError::Library(failure.to_string()))?;
        /// Looks `name` up in the library, as a function of the type it is
        /// assigned to.
        macro_rules! function {
            ($name:literal) => {{
                // SAFETY: the name is that of a function of the CUDA driver
                // with the signature of the field it fills, as `cuda.h` and
                // `cudaGL.h` declare it.
                let symbol = unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|_| CudaError::Missing($name))?;
                *symbol
            }};
        }
        Ok(Self {
            init: function!("cuInit"),
            cards_of_opengl: function!("cuGLGetDevices_v2"),
            context_create: function!("cuCtxCreate_v2"),
            context_push: function!("cuCtxPushCurrent_v2"),
            context_pop: function!("cuCtxPopCurrent_v2"),
            context_destroy: function!("cuCtxDestroy_v2"),
            register: function!("cuGraphicsGLRegisterImage"),
            unregister: function!("cuGraphicsUnregisterResource"),
            map: function!("cuGraphicsMapResources"),
            unmap: function!("cuGraphicsUnmapResources"),
            array_of: function!("cuGraphicsSubResourceGetMappedArray"),
            copy: function!("cuMemcpy2D_v2"),
            error_name: function!("cuGetErrorName"),
            _library: library,
        })
    }

    /// Turns what a call returned into a result.
    fn check(&self, doing: &'static str, code: CuResult) -> Result<(), CudaError> {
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
        Err(CudaError::Call { doing, code, name })
    }
}

/// Why a picture could not be reached through CUDA.
#[derive(Debug, Clone, thiserror::Error)]
pub(super) enum CudaError {
    /// The driver's library could not be loaded: the machine has no NVIDIA
    /// driver.
    #[error("libcuda.so.1 could not be loaded: {0}")]
    Library(String),
    /// The library lacks a function every version has.
    #[error("the CUDA driver has no {0}")]
    Missing(&'static str),
    /// The window draws with no card of NVIDIA's.
    #[error("the window draws with a card that CUDA does not know")]
    AnotherCard,
    /// The picture is not where the window can copy it from.
    #[error("the picture is in another context than the window's")]
    AnotherContext,
    /// What a copy goes to is not as large as what is copied.
    #[error("there is no room for the picture")]
    NoRoom,
    /// A call failed.
    #[error("{doing} failed: {name} ({code})")]
    Call {
        /// What was being done.
        doing: &'static str,
        /// The driver's code.
        code: CuResult,
        /// Its name for it.
        name: String,
    },
}
