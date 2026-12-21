//! A copier given buffers made as a desktop makes them on an NVIDIA card:
//! by GBM, in tiles the driver names, drawn into with OpenGL. These need
//! the card and its driver, and run by hand:
//!
//! ```text
//! cargo test -p cast-capture --features pipewire -- --ignored on_the_card
//! ```

#![allow(
    unsafe_code,
    reason = "the buffers, the drawing and the reading back are calls into GBM, OpenGL and CUDA"
)]

use std::ffi::{CStr, c_int, c_uint, c_void};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::Arc;

use cast_frame::GpuDevice;
use libloading::Library;

use super::*;

/// What `KWin` settles on with the NVIDIA driver, when it is offered.
const KWINS: u64 = 0x0300_0000_00e0_8014;
/// `BGRx`, as DRM names it.
const XRGB8888: u32 = 0x3432_5258;
const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
/// The picture is a grid of cells of one colour each.
const CELLS: (u32, u32) = (16, 9);

/// The colour of a cell in picture `index`: red, green, blue.
fn colour(column: u32, row: u32, index: u32) -> [u8; 3] {
    let shade = |value: u32| u8::try_from(value % 256).unwrap();
    [
        shade(column * 16 + index * 7),
        shade(row * 28 + index * 3),
        shade((column + row) * 8 + index * 11),
    ]
}

/// Looks `name` up in `library`, as the function type it is assigned to.
macro_rules! function {
    ($library:expr, $name:literal) => {
        // SAFETY: the name is that of a function of the library with the
        // signature of the place it is put, as its header declares it.
        *unsafe { $library.get(concat!($name, "\0").as_bytes()) }.unwrap()
    };
}

/// Looks a function of EGL or OpenGL up through EGL.
fn through_egl<T: Copy>(egl: &Library, name: &CStr) -> T {
    let address_of: unsafe extern "C" fn(*const std::ffi::c_char) -> *mut c_void =
        function!(egl, "eglGetProcAddress");
    // SAFETY: the name ends with a zero.
    let found = unsafe { address_of(name.as_ptr()) };
    assert!(!found.is_null(), "EGL has no {name:?}");
    assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
    // SAFETY: what EGL hands out under this name is the function of that
    // name, whose signature the caller gives as `T`.
    unsafe { std::mem::transmute_copy(&found) }
}

/// A context of CUDA on the first card, as the encoder would make it.
pub(in crate::backend::pipewire) fn encoders_card() -> (GpuDevice, Arc<Library>) {
    /// Destroys the context when the last device that holds it goes.
    struct Context(usize, Arc<Library>);
    impl Drop for Context {
        fn drop(&mut self) {
            let destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
                function!(self.1, "cuCtxDestroy_v2");
            // SAFETY: the context was made by the test and nothing uses it
            // any more.
            unsafe { destroy(ptr::with_exposed_provenance_mut(self.0)) };
        }
    }

    // SAFETY: loading the driver runs its initialization only.
    let cuda = Arc::new(unsafe { Library::new("libcuda.so.1") }.unwrap());
    let init: unsafe extern "C" fn(c_uint) -> c_int = function!(cuda, "cuInit");
    let device_get: unsafe extern "C" fn(*mut c_int, c_int) -> c_int =
        function!(cuda, "cuDeviceGet");
    let create: unsafe extern "C" fn(*mut *mut c_void, c_uint, c_int) -> c_int =
        function!(cuda, "cuCtxCreate_v2");
    let pop: unsafe extern "C" fn(*mut *mut c_void) -> c_int =
        function!(cuda, "cuCtxPopCurrent_v2");
    let (mut device, mut context, mut popped) = (0, ptr::null_mut(), ptr::null_mut());
    // SAFETY: what is made is written where it is asked for; the context
    // made current by its making is popped, as the copier pushes its own.
    unsafe {
        assert_eq!(init(0), 0);
        assert_eq!(device_get(&raw mut device, 0), 0);
        assert_eq!(create(&raw mut context, 0, device), 0);
        assert_eq!(pop(&raw mut popped), 0);
    }
    let number = context.expose_provenance();
    let owner = Context(number, Arc::clone(&cuda));
    (GpuDevice::new(number, Arc::new(owner)), cuda)
}

/// Buffers made by GBM on the card, as a desktop makes those it draws in.
struct Buffers {
    library: Library,
    device: *mut c_void,
    _node: File,
}

/// One buffer, and the descriptor it is lent with.
struct Buffer {
    object: *mut c_void,
    fd: OwnedFd,
    described: DmaBuf,
}

impl Buffers {
    fn on_the_card() -> Self {
        let node = File::options()
            .read(true)
            .write(true)
            .open("/dev/dri/renderD128")
            .unwrap();
        // SAFETY: loading GBM runs its initialization only.
        let library = unsafe { Library::new("libgbm.so.1") }.unwrap();
        let create: unsafe extern "C" fn(c_int) -> *mut c_void =
            function!(library, "gbm_create_device");
        // SAFETY: the node is open for as long as the device lives.
        let device = unsafe { create(node.as_raw_fd()) };
        assert!(!device.is_null());
        Self {
            library,
            device,
            _node: node,
        }
    }

    /// A buffer of `BGRx` pixels in tiles of `modifier`.
    fn make(&self, modifier: u64) -> Buffer {
        /// What the buffer is for: being drawn into.
        const RENDERING: u32 = 1 << 2;
        let create: unsafe extern "C" fn(
            *mut c_void,
            u32,
            u32,
            u32,
            *const u64,
            c_uint,
            u32,
        ) -> *mut c_void = function!(self.library, "gbm_bo_create_with_modifiers2");
        let fd_of: unsafe extern "C" fn(*mut c_void) -> c_int =
            function!(self.library, "gbm_bo_get_fd");
        let stride_of: unsafe extern "C" fn(*mut c_void) -> u32 =
            function!(self.library, "gbm_bo_get_stride");
        let offset_of: unsafe extern "C" fn(*mut c_void, c_int) -> u32 =
            function!(self.library, "gbm_bo_get_offset");
        let modifier_of: unsafe extern "C" fn(*mut c_void) -> u64 =
            function!(self.library, "gbm_bo_get_modifier");
        // SAFETY: the device lives; one modifier is given.
        let object = unsafe {
            create(
                self.device,
                WIDTH,
                HEIGHT,
                XRGB8888,
                &raw const modifier,
                1,
                RENDERING,
            )
        };
        assert!(
            !object.is_null(),
            "GBM made no buffer in tiles {modifier:#x}"
        );
        // SAFETY: the buffer lives, and its descriptor is the caller's.
        let fd = unsafe { OwnedFd::from_raw_fd(fd_of(object)) };
        // SAFETY: the buffer lives.
        let described = unsafe {
            DmaBuf {
                fd: fd.as_raw_fd(),
                offset: offset_of(object, 0),
                stride: stride_of(object),
                fourcc: XRGB8888,
                modifier: modifier_of(object),
                width: WIDTH,
                height: HEIGHT,
            }
        };
        Buffer {
            object,
            fd,
            described,
        }
    }

    fn unmake(&self, buffer: Buffer) {
        let destroy: unsafe extern "C" fn(*mut c_void) = function!(self.library, "gbm_bo_destroy");
        drop(buffer.fd);
        // SAFETY: the buffer was made here and is not used any more.
        unsafe { destroy(buffer.object) };
    }
}

impl Drop for Buffers {
    fn drop(&mut self) {
        let destroy: unsafe extern "C" fn(*mut c_void) =
            function!(self.library, "gbm_device_destroy");
        // SAFETY: every buffer of the device is gone.
        unsafe { destroy(self.device) };
    }
}

/// Draws picture `index` into `buffer` with the context of OpenGL current
/// on this thread, the copier's, and waits until the card has done so, as
/// a desktop does before it lends a buffer.
#[allow(
    clippy::too_many_lines,
    reason = "one call into OpenGL after another, in the order they are made"
)]
fn paint(buffer: &DmaBuf, index: u32) {
    // SAFETY: loading EGL runs its initialization only.
    let egl = unsafe { Library::new("libEGL.so.1") }.unwrap();
    let display: unsafe extern "C" fn() -> *mut c_void = through_egl(&egl, c"eglGetCurrentDisplay");
    let create_image: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        c_uint,
        *mut c_void,
        *const c_int,
    ) -> *mut c_void = through_egl(&egl, c"eglCreateImageKHR");
    let destroy_image: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint =
        through_egl(&egl, c"eglDestroyImageKHR");
    let gen_textures: unsafe extern "C" fn(c_int, *mut c_uint) =
        through_egl(&egl, c"glGenTextures");
    let bind_texture: unsafe extern "C" fn(c_uint, c_uint) = through_egl(&egl, c"glBindTexture");
    let texture_of_image: unsafe extern "C" fn(c_uint, *mut c_void) =
        through_egl(&egl, c"glEGLImageTargetTexture2DOES");
    let gen_framebuffers: unsafe extern "C" fn(c_int, *mut c_uint) =
        through_egl(&egl, c"glGenFramebuffers");
    let bind_framebuffer: unsafe extern "C" fn(c_uint, c_uint) =
        through_egl(&egl, c"glBindFramebuffer");
    let attach: unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint, c_int) =
        through_egl(&egl, c"glFramebufferTexture2D");
    let viewport: unsafe extern "C" fn(c_int, c_int, c_int, c_int) =
        through_egl(&egl, c"glViewport");
    let enable: unsafe extern "C" fn(c_uint) = through_egl(&egl, c"glEnable");
    let disable: unsafe extern "C" fn(c_uint) = through_egl(&egl, c"glDisable");
    let scissor: unsafe extern "C" fn(c_int, c_int, c_int, c_int) = through_egl(&egl, c"glScissor");
    let clear_colour: unsafe extern "C" fn(f32, f32, f32, f32) = through_egl(&egl, c"glClearColor");
    let clear: unsafe extern "C" fn(c_uint) = through_egl(&egl, c"glClear");
    let finish: unsafe extern "C" fn() = through_egl(&egl, c"glFinish");
    let delete_framebuffers: unsafe extern "C" fn(c_int, *const c_uint) =
        through_egl(&egl, c"glDeleteFramebuffers");
    let delete_textures: unsafe extern "C" fn(c_int, *const c_uint) =
        through_egl(&egl, c"glDeleteTextures");
    let gl_error: unsafe extern "C" fn() -> c_uint = through_egl(&egl, c"glGetError");

    let half =
        |bits: u64| c_int::from_ne_bytes(u32::try_from(bits & 0xFFFF_FFFF).unwrap().to_ne_bytes());
    let attributes = [
        0x3057,
        c_int::try_from(buffer.width).unwrap(),
        0x3056,
        c_int::try_from(buffer.height).unwrap(),
        0x3271,
        c_int::from_ne_bytes(buffer.fourcc.to_ne_bytes()),
        0x3272,
        buffer.fd,
        0x3273,
        c_int::try_from(buffer.offset).unwrap(),
        0x3274,
        c_int::try_from(buffer.stride).unwrap(),
        0x3443,
        half(buffer.modifier),
        0x3444,
        half(buffer.modifier >> 32),
        0x3038,
    ];
    let (mut texture, mut framebuffer) = (0, 0);
    // SAFETY: the copier's context is current on this thread, on the
    // display EGL says is current; the buffer is alive and described as
    // it is; the names are written where they are asked for and deleted
    // after the card is done with them.
    unsafe {
        let image = create_image(
            display(),
            ptr::null_mut(),
            0x3270,
            ptr::null_mut(),
            attributes.as_ptr(),
        );
        assert!(!image.is_null());
        gen_textures(1, &raw mut texture);
        bind_texture(0x0DE1, texture);
        texture_of_image(0x0DE1, image);
        gen_framebuffers(1, &raw mut framebuffer);
        bind_framebuffer(0x8D40, framebuffer);
        attach(0x8D40, 0x8CE0, 0x0DE1, texture, 0);
        let (width, height) = (buffer.width, buffer.height);
        viewport(
            0,
            0,
            c_int::try_from(width).unwrap(),
            c_int::try_from(height).unwrap(),
        );
        enable(0x0C11);
        for row in 0..CELLS.1 {
            for column in 0..CELLS.0 {
                let [red, green, blue] = colour(column, row, index);
                let (left, right) = (column * width / CELLS.0, (column + 1) * width / CELLS.0);
                let (top, bottom) = (row * height / CELLS.1, (row + 1) * height / CELLS.1);
                let at = |value: u32| c_int::try_from(value).unwrap();
                scissor(at(left), at(top), at(right - left), at(bottom - top));
                clear_colour(
                    f32::from(red) / 255.0,
                    f32::from(green) / 255.0,
                    f32::from(blue) / 255.0,
                    1.0,
                );
                clear(0x4000);
            }
        }
        disable(0x0C11);
        finish();
        assert_eq!(gl_error(), 0);
        bind_framebuffer(0x8D40, 0);
        delete_framebuffers(1, &raw const framebuffer);
        delete_textures(1, &raw const texture);
        destroy_image(display(), image);
    }
}

/// The pixels of `picture`, read back from the card: rows of red, green,
/// blue and a byte that means nothing.
fn read_back(cuda: &Library, device: &GpuDevice, picture: &cast_frame::GpuPicture) -> Vec<u8> {
    #[repr(C)]
    struct Copy2d {
        src_x: usize,
        src_y: usize,
        src_type: c_uint,
        src_host: *const c_void,
        src_device: u64,
        src_array: *mut c_void,
        src_pitch: usize,
        dst_x: usize,
        dst_y: usize,
        dst_type: c_uint,
        dst_host: *mut c_void,
        dst_device: u64,
        dst_array: *mut c_void,
        dst_pitch: usize,
        width: usize,
        height: usize,
    }
    let push: unsafe extern "C" fn(*mut c_void) -> c_int = function!(cuda, "cuCtxPushCurrent_v2");
    let pop: unsafe extern "C" fn(*mut *mut c_void) -> c_int =
        function!(cuda, "cuCtxPopCurrent_v2");
    let copy: unsafe extern "C" fn(*const Copy2d) -> c_int = function!(cuda, "cuMemcpy2D_v2");
    let row = usize::try_from(WIDTH).unwrap() * 4;
    let rows = usize::try_from(HEIGHT).unwrap();
    let mut pixels = vec![0_u8; row * rows];
    let description = Copy2d {
        src_x: 0,
        src_y: 0,
        src_type: 2,
        src_host: ptr::null(),
        src_device: picture.address(),
        src_array: ptr::null_mut(),
        src_pitch: picture.pitch(),
        dst_x: 0,
        dst_y: 0,
        dst_type: 1,
        dst_host: pixels.as_mut_ptr().cast(),
        dst_device: 0,
        dst_array: ptr::null_mut(),
        dst_pitch: row,
        width: row,
        height: rows,
    };
    let mut popped = ptr::null_mut();
    // SAFETY: the context lives while the device does; the picture is in
    // its memory, `rows` rows of `pitch` bytes, and the host memory has
    // room for them all.
    unsafe {
        assert_eq!(push(ptr::with_exposed_provenance_mut(device.context())), 0);
        assert_eq!(copy(&raw const description), 0);
        assert_eq!(pop(&raw mut popped), 0);
    }
    pixels
}

/// The cells of picture `index` that `pixels` does not show as painted.
fn wrong_cells(pixels: &[u8], index: u32) -> Vec<(u32, u32)> {
    let row = usize::try_from(WIDTH).unwrap() * 4;
    let mut wrong = Vec::new();
    for cell_row in 0..CELLS.1 {
        for column in 0..CELLS.0 {
            // A pixel within the cell, off its middle so that a picture
            // upside down or in the wrong tiles lands elsewhere.
            let x = column * WIDTH / CELLS.0 + 3;
            let y = cell_row * HEIGHT / CELLS.1 + 5;
            let at = usize::try_from(y).unwrap() * row + usize::try_from(x).unwrap() * 4;
            if pixels[at..at + 3] != colour(column, cell_row, index) {
                wrong.push((column, cell_row));
            }
        }
    }
    wrong
}

#[test]
#[ignore = "needs an NVIDIA card and its driver"]
fn the_card_reads_the_tiles_a_desktop_draws_in() {
    let (device, _cuda) = encoders_card();
    let copier = Copier::onto(&device).unwrap();

    let modifiers = copier.modifiers(XRGB8888).unwrap();

    assert!(modifiers.contains(&KWINS), "read: {modifiers:#x?}");
    // Memory laid out row by row is read only as an external texture.
    assert!(!modifiers.contains(&0), "read: {modifiers:#x?}");
}

#[test]
#[ignore = "needs an NVIDIA card and its driver"]
fn a_picture_on_the_card_is_copied_as_it_was_drawn() {
    let (device, cuda) = encoders_card();
    let mut copier = Copier::onto(&device).unwrap();
    let buffers = Buffers::on_the_card();
    for modifier in [KWINS, copier.modifiers(XRGB8888).unwrap()[0]] {
        let buffer = buffers.make(modifier);

        for index in 0..3 {
            paint(&buffer.described, index);
            let picture = copier.copy(&buffer.described).unwrap();

            let pixels = read_back(&cuda, &device, &picture);
            let wrong = wrong_cells(&pixels, index);
            assert!(
                wrong.is_empty(),
                "picture {index} in tiles {modifier:#x}: cells {wrong:?} are not as drawn"
            );
        }
        buffers.unmake(buffer);
    }
}

#[test]
#[ignore = "needs an NVIDIA card and its driver"]
fn a_picture_kept_is_not_written_over_and_its_memory_serves_again_once_it_goes() {
    let (device, cuda) = encoders_card();
    let mut copier = Copier::onto(&device).unwrap();
    let buffers = Buffers::on_the_card();
    let buffer = buffers.make(KWINS);

    paint(&buffer.described, 0);
    let kept = copier.copy(&buffer.described).unwrap();
    paint(&buffer.described, 1);
    let next = copier.copy(&buffer.described).unwrap();

    // The desktop drew again into its buffer; the picture kept is the
    // capturer's and stays as it was, as a host keeps a still screen.
    assert_ne!(kept.address(), next.address());
    assert_eq!(
        wrong_cells(&read_back(&cuda, &device, &kept), 0),
        [],
        "cells not as drawn"
    );
    assert_eq!(
        wrong_cells(&read_back(&cuda, &device, &next), 1),
        [],
        "cells not as drawn"
    );
    let address = kept.address();
    drop(kept);
    paint(&buffer.described, 2);
    let again = copier.copy(&buffer.described).unwrap();
    assert_eq!(
        again.address(),
        address,
        "the memory of a picture that went was not used again"
    );
    assert_eq!(
        wrong_cells(&read_back(&cuda, &device, &again), 2),
        [],
        "cells not as drawn"
    );
    drop((next, again));
    buffers.unmake(buffer);
}
