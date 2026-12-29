//! The CUDA driver, loaded when a capturer copies onto the card: the
//! texture of OpenGL a picture is put in, and the memory of the encoder's
//! context it is copied to.

#![allow(
    unsafe_code,
    reason = "every function in this module is a call into the CUDA driver's C interface"
)]

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError};

use cast_frame::{GpuDevice, GpuLayout, GpuPicture};
use libloading::Library;

use super::CardError;

/// Bytes a pixel takes in the memory a picture is copied to.
const PIXEL: usize = 4;

type CuResult = c_int;
type CuContext = *mut c_void;
type CuStream = *mut c_void;
type CuArray = *mut c_void;
type CuResource = *mut c_void;
type CuAddress = u64;

/// `CU_GRAPHICS_REGISTER_FLAGS_READ_ONLY`: CUDA only reads the texture.
const READ_ONLY: c_uint = 1;
/// `CU_STREAM_NON_BLOCKING`: the copies wait for nobody else's work.
const NON_BLOCKING: c_uint = 1;
/// `CU_MEMORYTYPE_DEVICE` and `CU_MEMORYTYPE_ARRAY`.
const DEVICE: c_uint = 2;
const ARRAY: c_uint = 3;
/// `GL_TEXTURE_2D`.
const TEXTURE_2D: c_uint = 0x0DE1;

/// `CUDA_MEMCPY2D`: a copy of rows from one place to another.
#[repr(C)]
struct Copy2d {
    src_x_in_bytes: usize,
    src_y: usize,
    src_memory_type: c_uint,
    src_host: *const c_void,
    src_device: CuAddress,
    src_array: CuArray,
    src_pitch: usize,
    dst_x_in_bytes: usize,
    dst_y: usize,
    dst_memory_type: c_uint,
    dst_host: *mut c_void,
    dst_device: CuAddress,
    dst_array: CuArray,
    dst_pitch: usize,
    width_in_bytes: usize,
    height: usize,
}

/// The functions of the driver that are called, and the library that
/// holds them.
struct Driver {
    push: unsafe extern "C" fn(CuContext) -> CuResult,
    pop: unsafe extern "C" fn(*mut CuContext) -> CuResult,
    device_of_context: unsafe extern "C" fn(*mut c_int) -> CuResult,
    create_stream: unsafe extern "C" fn(*mut CuStream, c_uint) -> CuResult,
    destroy_stream: unsafe extern "C" fn(CuStream) -> CuResult,
    synchronize: unsafe extern "C" fn(CuStream) -> CuResult,
    register_texture: unsafe extern "C" fn(*mut CuResource, c_uint, c_uint, c_uint) -> CuResult,
    unregister: unsafe extern "C" fn(CuResource) -> CuResult,
    map: unsafe extern "C" fn(c_uint, *mut CuResource, CuStream) -> CuResult,
    unmap: unsafe extern "C" fn(c_uint, *mut CuResource, CuStream) -> CuResult,
    array_of: unsafe extern "C" fn(*mut CuArray, CuResource, c_uint, c_uint) -> CuResult,
    copy: unsafe extern "C" fn(*const Copy2d, CuStream) -> CuResult,
    allocate: unsafe extern "C" fn(*mut CuAddress, *mut usize, usize, usize, c_uint) -> CuResult,
    free: unsafe extern "C" fn(CuAddress) -> CuResult,
    error_name: unsafe extern "C" fn(CuResult, *mut *const c_char) -> CuResult,
    /// What the functions are in: unloaded last.
    _library: Library,
}

// SAFETY: the driver's functions may be called from any thread, and the
// table does not change once it is loaded.
unsafe impl Send for Driver {}
// SAFETY: as above.
unsafe impl Sync for Driver {}

impl Driver {
    fn load() -> Result<Self, CardError> {
        // SAFETY: loading the driver of the card runs its initialization,
        // which has no requirement of its caller.
        let library =
            unsafe { Library::new("libcuda.so.1") }.map_err(|source| CardError::Load {
                library: "libcuda.so.1",
                source,
            })?;
        /// Looks `name` up in the library, as a function of the type it is
        /// assigned to.
        macro_rules! function {
            ($name:literal) => {{
                // SAFETY: the name is that of a function of the CUDA driver
                // with the signature of the field it fills, as `cuda.h`
                // declares it.
                let symbol = unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|_| CardError::Missing($name))?;
                *symbol
            }};
        }
        Ok(Self {
            push: function!("cuCtxPushCurrent_v2"),
            pop: function!("cuCtxPopCurrent_v2"),
            device_of_context: function!("cuCtxGetDevice"),
            create_stream: function!("cuStreamCreate"),
            destroy_stream: function!("cuStreamDestroy_v2"),
            synchronize: function!("cuStreamSynchronize"),
            register_texture: function!("cuGraphicsGLRegisterImage"),
            unregister: function!("cuGraphicsUnregisterResource"),
            map: function!("cuGraphicsMapResources"),
            unmap: function!("cuGraphicsUnmapResources"),
            array_of: function!("cuGraphicsSubResourceGetMappedArray"),
            copy: function!("cuMemcpy2DAsync_v2"),
            allocate: function!("cuMemAllocPitch_v2"),
            free: function!("cuMemFree_v2"),
            error_name: function!("cuGetErrorName"),
            _library: library,
        })
    }

    /// Turns what a call returned into a result.
    fn check(&self, doing: &'static str, code: CuResult) -> Result<(), CardError> {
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
            unsafe { std::ffi::CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned()
        };
        Err(CardError::Cuda { doing, code, name })
    }
}

/// The context of the encoder, made current on this thread for as long as
/// this lives.
struct Current<'a> {
    driver: &'a Driver,
}

impl<'a> Current<'a> {
    fn on(driver: &'a Driver, context: usize) -> Result<Self, CardError> {
        // SAFETY: the context is alive: the device it came with is held by
        // whoever asks. Making it current affects this thread alone.
        let pushed = unsafe { (driver.push)(ptr::with_exposed_provenance_mut(context)) };
        driver.check("making the encoder's context current", pushed)?;
        Ok(Self { driver })
    }
}

impl Drop for Current<'_> {
    fn drop(&mut self) {
        let mut popped = ptr::null_mut();
        // SAFETY: undoes the push this guard made on this thread.
        unsafe { (self.driver.pop)(&raw mut popped) };
    }
}

/// The encoder's card as CUDA sees it, for one capturer.
pub(super) struct Cuda {
    driver: Arc<Driver>,
    device: GpuDevice,
    /// Where this capturer's copies are queued.
    stream: CuStream,
    /// Memory a picture can be copied to, kept for the next.
    pool: Arc<Pool>,
}

impl Cuda {
    /// Loads the driver and readies copies into memory of `device`'s
    /// context.
    pub(super) fn on(device: &GpuDevice) -> Result<Self, CardError> {
        let driver = Arc::new(Driver::load()?);
        let mut stream = ptr::null_mut();
        {
            let _current = Current::on(&driver, device.context())?;
            // SAFETY: makes a stream in the current context; the handle is
            // written where it is asked for.
            let made = unsafe { (driver.create_stream)(&raw mut stream, NON_BLOCKING) };
            driver.check("making a stream of copies", made)?;
        }
        let pool = Arc::new(Pool {
            driver: Arc::clone(&driver),
            device: device.clone(),
            free: Mutex::new(Vec::new()),
        });
        Ok(Self {
            driver,
            device: device.clone(),
            stream,
            pool,
        })
    }

    /// The number by which the CUDA driver knows the card of the context.
    pub(super) fn ordinal(&self) -> Result<c_int, CardError> {
        let _current = Current::on(&self.driver, self.device.context())?;
        let mut ordinal = 0;
        // SAFETY: asks for the device of the current context, which is
        // written where it is asked for.
        let asked = unsafe { (self.driver.device_of_context)(&raw mut ordinal) };
        self.driver
            .check("finding the card of the encoder", asked)?;
        Ok(ordinal)
    }

    /// Lets CUDA read `texture`, a texture of OpenGL in the context that is
    /// current on this thread.
    pub(super) fn register(&self, texture: c_uint) -> Result<Registered, CardError> {
        let _current = Current::on(&self.driver, self.device.context())?;
        let mut resource = ptr::null_mut();
        // SAFETY: the texture is alive in the context of OpenGL current on
        // this thread, and the resource is written where it is asked for.
        let registered = unsafe {
            (self.driver.register_texture)(&raw mut resource, texture, TEXTURE_2D, READ_ONLY)
        };
        self.driver
            .check("letting CUDA read a texture of OpenGL", registered)?;
        Ok(Registered {
            driver: Arc::clone(&self.driver),
            context: self.device.context(),
            resource,
        })
    }

    /// Copies the picture `texture` holds, `width` by `height` pixels, into
    /// memory of the encoder's context, once the work OpenGL was asked
    /// for before is done.
    pub(super) fn copy(
        &self,
        texture: &Registered,
        width: u32,
        height: u32,
    ) -> Result<GpuPicture, CardError> {
        let _current = Current::on(&self.driver, self.device.context())?;
        let (width, height) = (
            usize::try_from(width).map_err(|_| CardError::TooLarge)?,
            usize::try_from(height).map_err(|_| CardError::TooLarge)?,
        );
        let memory = self.pool.take(width, height)?;
        let mut resource = texture.resource;
        // SAFETY: the resource is registered in this context, and is not
        // mapped: every map below is undone before this returns.
        let mapped = unsafe { (self.driver.map)(1, &raw mut resource, self.stream) };
        self.driver.check("handing the texture to CUDA", mapped)?;
        let copied = (|| {
            let mut array = ptr::null_mut();
            // SAFETY: the resource is mapped; its only level of its only
            // layer is written where it is asked for.
            let found = unsafe { (self.driver.array_of)(&raw mut array, resource, 0, 0) };
            self.driver.check("reading the texture from CUDA", found)?;
            let copy = Copy2d {
                src_x_in_bytes: 0,
                src_y: 0,
                src_memory_type: ARRAY,
                src_host: ptr::null(),
                src_device: 0,
                src_array: array,
                src_pitch: 0,
                dst_x_in_bytes: 0,
                dst_y: 0,
                dst_memory_type: DEVICE,
                dst_host: ptr::null_mut(),
                dst_device: memory.address,
                dst_array: ptr::null_mut(),
                dst_pitch: memory.pitch,
                width_in_bytes: width * PIXEL,
                height,
            };
            // SAFETY: the array is the texture's, at least as large as the
            // picture, and the memory was allocated for `height` rows of
            // `pitch` bytes, at least `width` pixels each. The description
            // lives through the call, which only queues the copy.
            let queued = unsafe { (self.driver.copy)(&raw const copy, self.stream) };
            self.driver.check("copying the picture on the card", queued)
        })();
        // SAFETY: undoes the map above, after the copy in the same stream.
        let unmapped = unsafe { (self.driver.unmap)(1, &raw mut resource, self.stream) };
        copied?;
        self.driver
            .check("taking the texture back from CUDA", unmapped)?;
        // The picture goes to an encoder that works in streams of its own.
        // SAFETY: waits for the work queued in this capturer's stream.
        let done = unsafe { (self.driver.synchronize)(self.stream) };
        self.driver.check("waiting for the copy", done)?;
        let (address, pitch) = (memory.address, memory.pitch);
        let lease = Lease {
            pool: Arc::clone(&self.pool),
            memory: Some(memory),
        };
        Ok(GpuPicture::new(
            self.device.clone(),
            GpuLayout::Rgbx,
            address,
            pitch,
            Box::new(lease),
        ))
    }
}

impl Drop for Cuda {
    fn drop(&mut self) {
        if let Ok(_current) = Current::on(&self.driver, self.device.context()) {
            // SAFETY: the stream was made in this context, and every copy
            // queued in it has been waited for.
            unsafe { (self.driver.destroy_stream)(self.stream) };
        }
    }
}

/// A texture of OpenGL that CUDA may read, until this is dropped.
pub(super) struct Registered {
    driver: Arc<Driver>,
    context: usize,
    resource: CuResource,
}

impl Drop for Registered {
    fn drop(&mut self) {
        if let Ok(_current) = Current::on(&self.driver, self.context) {
            // SAFETY: the resource was registered in this context and is not
            // mapped. Its texture is still alive: this goes first.
            unsafe { (self.driver.unregister)(self.resource) };
        }
    }
}

/// Memory of the encoder's context, for pictures of one size.
struct Memory {
    address: CuAddress,
    pitch: usize,
    width: usize,
    height: usize,
}

/// The memory pictures are copied to: given back when a picture goes, and
/// handed out again for the next. Freed when the capturer and every
/// picture of it are gone.
struct Pool {
    driver: Arc<Driver>,
    /// Keeps the context the memory belongs to.
    device: GpuDevice,
    free: Mutex<Vec<Memory>>,
}

impl Pool {
    /// Memory for a picture of `width` by `height` pixels: some that was
    /// given back, or new.
    fn take(&self, width: usize, height: usize) -> Result<Memory, CardError> {
        let kept = {
            let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
            // What fits another size is of no more use.
            let (fitting, other): (Vec<Memory>, Vec<Memory>) = free
                .drain(..)
                .partition(|memory| (memory.width, memory.height) == (width, height));
            *free = fitting;
            let kept = free.pop();
            drop(free);
            self.release(other);
            kept
        };
        if let Some(memory) = kept {
            return Ok(memory);
        }
        let (mut address, mut pitch) = (0, 0);
        let row = width.checked_mul(PIXEL).ok_or(CardError::TooLarge)?;
        // SAFETY: allocates in the current context, which the caller made
        // current; what is made is written where it is asked for.
        let allocated =
            unsafe { (self.driver.allocate)(&raw mut address, &raw mut pitch, row, height, 16) };
        self.driver
            .check("allocating memory for a picture", allocated)?;
        Ok(Memory {
            address,
            pitch,
            width,
            height,
        })
    }

    /// Frees `memory`.
    fn release(&self, memory: Vec<Memory>) {
        if memory.is_empty() {
            return;
        }
        if let Ok(_current) = Current::on(&self.driver, self.device.context()) {
            for memory in memory {
                // SAFETY: the memory was allocated in this context, and no
                // picture points at it any more.
                unsafe { (self.driver.free)(memory.address) };
            }
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let free = std::mem::take(self.free.get_mut().unwrap_or_else(PoisonError::into_inner));
        self.release(free);
    }
}

/// Holds the memory of one picture, and gives it back to the pool when
/// the picture goes.
struct Lease {
    pool: Arc<Pool>,
    memory: Option<Memory>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(memory) = self.memory.take() {
            self.pool
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(memory);
        }
    }
}
