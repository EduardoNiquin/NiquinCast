//! EGL and OpenGL, loaded when a capturer copies onto the card: a
//! DMA-BUF of the desktop is read as a texture and drawn into one of this
//! capturer's own, without a window.

#![allow(
    unsafe_code,
    reason = "every function in this module is a call into the C interfaces of EGL and OpenGL"
)]

use std::ffi::{CStr, c_int, c_uint, c_void};
use std::ptr;
use std::rc::Rc;

use libloading::Library;

use super::{CardError, DmaBuf};

type Display = *mut c_void;
type Context = *mut c_void;
type Image = *mut c_void;
type Device = *mut c_void;

const EGL_NONE: c_int = 0x3038;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_OPENGL_API: c_uint = 0x30A2;
const EGL_PLATFORM_DEVICE: c_uint = 0x313F;
const EGL_CUDA_DEVICE_NV: c_int = 0x323A;
const EGL_LINUX_DMA_BUF: c_uint = 0x3270;
const EGL_LINUX_DRM_FOURCC: c_int = 0x3271;
const EGL_DMA_BUF_PLANE0_FD: c_int = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET: c_int = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH: c_int = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO: c_int = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI: c_int = 0x3444;

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_RGBA8: c_uint = 0x8058;
const GL_READ_FRAMEBUFFER: c_uint = 0x8CA8;
const GL_DRAW_FRAMEBUFFER: c_uint = 0x8CA9;
const GL_COLOR_ATTACHMENT0: c_uint = 0x8CE0;
const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;
const GL_NEAREST: c_uint = 0x2600;

/// Declares the functions of EGL and OpenGL that are called, by the name
/// each has there and its signature as their headers declare it, and how
/// they are looked up.
macro_rules! functions {
    ($($field:ident: $name:literal => $signature:ty,)*) => {
        /// The functions of EGL and OpenGL that are called, and the library
        /// that holds them.
        struct Functions {
            $($field: $signature,)*
            /// What the functions are in: unloaded last.
            _library: Library,
        }

        impl Functions {
            fn load() -> Result<Self, CardError> {
                // SAFETY: loading the library of EGL runs its
                // initialization, which has no requirement of its caller.
                let library = unsafe { Library::new("libEGL.so.1") }
                    .map_err(|source| CardError::Load { library: "libEGL.so.1", source })?;
                let address_of: unsafe extern "C" fn(*const std::ffi::c_char) -> *mut c_void =
                    // SAFETY: the name is that of EGL's function to look
                    // up others, with the signature given.
                    *unsafe { library.get(b"eglGetProcAddress\0") }
                        .map_err(|_| CardError::Missing("eglGetProcAddress"))?;
                Ok(Self {
                    $($field: {
                        let name = CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes())
                            .map_err(|_| CardError::Missing($name))?;
                        // SAFETY: the name ends with a zero. EGL hands out
                        // the functions of its extensions and of OpenGL.
                        let found = unsafe { address_of(name.as_ptr()) };
                        if found.is_null() {
                            return Err(CardError::Missing($name));
                        }
                        // SAFETY: what EGL hands out under this name is the
                        // function of that name, which has this signature.
                        unsafe { std::mem::transmute::<*mut c_void, $signature>(found) }
                    },)*
                    _library: library,
                })
            }
        }
    };
}

functions! {
    initialize: "eglInitialize" => unsafe extern "C" fn(Display, *mut c_int, *mut c_int) -> c_uint,
    bind_api: "eglBindAPI" => unsafe extern "C" fn(c_uint) -> c_uint,
    create_context: "eglCreateContext" => unsafe extern "C" fn(Display, *mut c_void, Context, *const c_int) -> Context,
    destroy_context: "eglDestroyContext" => unsafe extern "C" fn(Display, Context) -> c_uint,
    make_current: "eglMakeCurrent" => unsafe extern "C" fn(Display, *mut c_void, *mut c_void, Context) -> c_uint,
    last_error: "eglGetError" => unsafe extern "C" fn() -> c_int,
    query_devices: "eglQueryDevicesEXT" => unsafe extern "C" fn(c_int, *mut Device, *mut c_int) -> c_uint,
    query_device: "eglQueryDeviceAttribEXT" => unsafe extern "C" fn(Device, c_int, *mut isize) -> c_uint,
    display_of: "eglGetPlatformDisplayEXT" => unsafe extern "C" fn(c_uint, *mut c_void, *const c_int) -> Display,
    modifiers: "eglQueryDmaBufModifiersEXT" => unsafe extern "C" fn(Display, c_int, c_int, *mut u64, *mut c_uint, *mut c_int) -> c_uint,
    create_image: "eglCreateImageKHR" => unsafe extern "C" fn(Display, Context, c_uint, *mut c_void, *const c_int) -> Image,
    destroy_image: "eglDestroyImageKHR" => unsafe extern "C" fn(Display, Image) -> c_uint,
    gen_textures: "glGenTextures" => unsafe extern "C" fn(c_int, *mut c_uint),
    delete_textures: "glDeleteTextures" => unsafe extern "C" fn(c_int, *const c_uint),
    bind_texture: "glBindTexture" => unsafe extern "C" fn(c_uint, c_uint),
    texture_of_image: "glEGLImageTargetTexture2DOES" => unsafe extern "C" fn(c_uint, Image),
    texture_storage: "glTexStorage2D" => unsafe extern "C" fn(c_uint, c_int, c_uint, c_int, c_int),
    gen_framebuffers: "glGenFramebuffers" => unsafe extern "C" fn(c_int, *mut c_uint),
    delete_framebuffers: "glDeleteFramebuffers" => unsafe extern "C" fn(c_int, *const c_uint),
    bind_framebuffer: "glBindFramebuffer" => unsafe extern "C" fn(c_uint, c_uint),
    attach_texture: "glFramebufferTexture2D" => unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint, c_int),
    blit: "glBlitFramebuffer" => unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint),
    gl_error: "glGetError" => unsafe extern "C" fn() -> c_uint,
}

impl Functions {
    /// The error of the last call of EGL that failed.
    fn egl_failure(&self, doing: &'static str) -> CardError {
        // SAFETY: reads the error of this thread.
        let code = unsafe { (self.last_error)() };
        CardError::Egl { doing, code }
    }

    /// Whether the calls of OpenGL since the last look went well.
    fn gl_check(&self, doing: &'static str) -> Result<(), CardError> {
        // SAFETY: reads the error of the context current on this thread.
        match unsafe { (self.gl_error)() } {
            0 => Ok(()),
            code => Err(CardError::Gl { doing, code }),
        }
    }
}

/// A context of OpenGL on the encoder's card, without a window, current
/// on the thread that made it for as long as it lives.
pub(super) struct Gl {
    functions: Rc<Functions>,
    display: Display,
    context: Context,
}

impl Gl {
    /// Makes a context on the card that CUDA numbers `ordinal`, and makes
    /// it current on this thread.
    pub(super) fn on(ordinal: c_int) -> Result<Self, CardError> {
        let functions = Rc::new(Functions::load()?);
        let display = display_of(&functions, ordinal)?;
        let (mut major, mut minor) = (0, 0);
        // SAFETY: the display is EGL's, and the version is written where
        // it is asked for. A display initialized twice stays initialized
        // once; it is never terminated, as another part of this process
        // may use it.
        if unsafe { (functions.initialize)(display, &raw mut major, &raw mut minor) } == 0 {
            return Err(functions.egl_failure("initializing EGL on the card"));
        }
        // SAFETY: affects this thread alone.
        if unsafe { (functions.bind_api)(EGL_OPENGL_API) } == 0 {
            return Err(functions.egl_failure("choosing OpenGL"));
        }
        let no_attributes = [EGL_NONE];
        // SAFETY: a context without a configuration, as the display
        // allows, sharing nothing; the attributes end with EGL_NONE.
        let context = unsafe {
            (functions.create_context)(
                display,
                ptr::null_mut(),
                ptr::null_mut(),
                no_attributes.as_ptr(),
            )
        };
        if context.is_null() {
            return Err(functions.egl_failure("making a context of OpenGL"));
        }
        let gl = Self {
            functions,
            display,
            context,
        };
        // SAFETY: the context is alive and drawn with no surface, which the
        // display allows.
        let current = unsafe {
            (gl.functions.make_current)(display, ptr::null_mut(), ptr::null_mut(), context)
        };
        if current == 0 {
            return Err(gl.functions.egl_failure("making the context current"));
        }
        Ok(gl)
    }

    /// The modifiers of the layout `fourcc` that this card reads as a
    /// texture, in the order EGL gives them.
    ///
    /// Those it reads only as a texture of another kind (external), as it
    /// does memory laid out row by row, are left out: what is drawn from
    /// here is a texture of the plain kind.
    pub(super) fn modifiers(&self, fourcc: u32) -> Result<Vec<u64>, CardError> {
        let fourcc = c_int::from_ne_bytes(fourcc.to_ne_bytes());
        let mut count = 0;
        // SAFETY: with no room given, EGL writes only how many there are.
        let counted = unsafe {
            (self.functions.modifiers)(
                self.display,
                fourcc,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &raw mut count,
            )
        };
        if counted == 0 {
            return Err(self.functions.egl_failure("counting modifiers"));
        }
        let room = usize::try_from(count).unwrap_or(0);
        let mut modifiers = vec![0; room];
        let mut external = vec![0; room];
        // SAFETY: both lists have room for `count` entries.
        let listed = unsafe {
            (self.functions.modifiers)(
                self.display,
                fourcc,
                count,
                modifiers.as_mut_ptr(),
                external.as_mut_ptr(),
                &raw mut count,
            )
        };
        if listed == 0 {
            return Err(self.functions.egl_failure("listing modifiers"));
        }
        let listed = usize::try_from(count).unwrap_or(0).min(room);
        Ok(modifiers
            .into_iter()
            .zip(external)
            .take(listed)
            .filter(|(_, external)| *external == 0)
            .map(|(modifier, _)| modifier)
            .collect())
    }

    /// A texture of this capturer's own of `width` by `height` pixels, red
    /// first, that pictures are drawn into.
    pub(super) fn target(&self, width: u32, height: u32) -> Result<Target, CardError> {
        let size = (
            c_int::try_from(width).map_err(|_| CardError::TooLarge)?,
            c_int::try_from(height).map_err(|_| CardError::TooLarge)?,
        );
        let functions = &self.functions;
        let mut target = Target {
            functions: Rc::clone(functions),
            texture: 0,
            framebuffer: 0,
            size,
        };
        // SAFETY: the context is current on this thread. The names are
        // written where they are asked for, and the storage is of the
        // texture just bound.
        unsafe {
            (functions.gen_textures)(1, &raw mut target.texture);
            (functions.bind_texture)(GL_TEXTURE_2D, target.texture);
            (functions.texture_storage)(GL_TEXTURE_2D, 1, GL_RGBA8, size.0, size.1);
            (functions.gen_framebuffers)(1, &raw mut target.framebuffer);
            (functions.bind_framebuffer)(GL_DRAW_FRAMEBUFFER, target.framebuffer);
            (functions.attach_texture)(
                GL_DRAW_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                target.texture,
                0,
            );
        }
        functions.gl_check("making a texture for pictures")?;
        Ok(target)
    }

    /// Draws the picture `buffer` holds into `target`, which is as large.
    pub(super) fn draw(&self, buffer: &DmaBuf, target: &Target) -> Result<(), CardError> {
        let functions = &self.functions;
        let (width, height) = target.size;
        let pitch = c_int::try_from(buffer.stride).map_err(|_| CardError::TooLarge)?;
        let offset = c_int::try_from(buffer.offset).map_err(|_| CardError::TooLarge)?;
        // EGL takes 32 bits at a time, whatever their sign.
        let half = |bits: u64| {
            c_int::from_ne_bytes(u32::try_from(bits & 0xFFFF_FFFF).unwrap_or(0).to_ne_bytes())
        };
        let attributes = [
            EGL_WIDTH,
            width,
            EGL_HEIGHT,
            height,
            EGL_LINUX_DRM_FOURCC,
            c_int::from_ne_bytes(buffer.fourcc.to_ne_bytes()),
            EGL_DMA_BUF_PLANE0_FD,
            buffer.fd,
            EGL_DMA_BUF_PLANE0_OFFSET,
            offset,
            EGL_DMA_BUF_PLANE0_PITCH,
            pitch,
            EGL_DMA_BUF_PLANE0_MODIFIER_LO,
            half(buffer.modifier),
            EGL_DMA_BUF_PLANE0_MODIFIER_HI,
            half(buffer.modifier >> 32),
            EGL_NONE,
        ];
        // SAFETY: the attributes describe a DMA-BUF that the stream lends
        // while this runs, and end with EGL_NONE. EGL takes its own
        // reference to the buffer.
        let image = unsafe {
            (functions.create_image)(
                self.display,
                ptr::null_mut(),
                EGL_LINUX_DMA_BUF,
                ptr::null_mut(),
                attributes.as_ptr(),
            )
        };
        if image.is_null() {
            return Err(functions.egl_failure("reading a DMA-BUF of the desktop"));
        }
        let (mut texture, mut framebuffer) = (0, 0);
        // SAFETY: the context is current on this thread; the image is
        // alive until it is destroyed below, after the commands that read
        // it were given, which the card runs in order. The names are
        // written where they are asked for and deleted below; the target
        // is alive and as large as the picture.
        unsafe {
            (functions.gen_textures)(1, &raw mut texture);
            (functions.bind_texture)(GL_TEXTURE_2D, texture);
            (functions.texture_of_image)(GL_TEXTURE_2D, image);
            let read = functions.gl_check("taking a DMA-BUF of the desktop as a texture");
            if read.is_ok() {
                (functions.gen_framebuffers)(1, &raw mut framebuffer);
                (functions.bind_framebuffer)(GL_READ_FRAMEBUFFER, framebuffer);
                (functions.attach_texture)(
                    GL_READ_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    texture,
                    0,
                );
                (functions.bind_framebuffer)(GL_DRAW_FRAMEBUFFER, target.framebuffer);
                (functions.blit)(
                    0,
                    0,
                    width,
                    height,
                    0,
                    0,
                    width,
                    height,
                    GL_COLOR_BUFFER_BIT,
                    GL_NEAREST,
                );
            }
            let drawn = read.and_then(|()| functions.gl_check("drawing a picture of the desktop"));
            (functions.bind_framebuffer)(GL_READ_FRAMEBUFFER, 0);
            (functions.delete_framebuffers)(1, &raw const framebuffer);
            (functions.delete_textures)(1, &raw const texture);
            (functions.destroy_image)(self.display, image);
            drawn
        }
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // SAFETY: lets go of the context on this thread and destroys it;
        // every object of it is gone, as they go first.
        unsafe {
            (self.functions.make_current)(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            (self.functions.destroy_context)(self.display, self.context);
        }
    }
}

/// A texture of the capturer's own, with what draws into it.
pub(super) struct Target {
    functions: Rc<Functions>,
    texture: c_uint,
    framebuffer: c_uint,
    size: (c_int, c_int),
}

impl Target {
    /// The name of the texture, for CUDA.
    pub(super) const fn texture(&self) -> c_uint {
        self.texture
    }

    /// Whether it is `width` by `height` pixels.
    pub(super) fn is(&self, width: u32, height: u32) -> bool {
        c_int::try_from(width) == Ok(self.size.0) && c_int::try_from(height) == Ok(self.size.1)
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: the context these were made in is current on this thread:
        // a target goes before its context.
        unsafe {
            (self.functions.delete_framebuffers)(1, &raw const self.framebuffer);
            (self.functions.delete_textures)(1, &raw const self.texture);
        }
    }
}

/// The display of EGL on the card that CUDA numbers `ordinal`.
fn display_of(functions: &Functions, ordinal: c_int) -> Result<Display, CardError> {
    const MOST: usize = 16;
    let mut devices = [ptr::null_mut(); MOST];
    let mut count = 0;
    // SAFETY: the list has room for `MOST` devices, and how many there are
    // is written where it is asked for.
    let listed = unsafe {
        (functions.query_devices)(
            c_int::try_from(MOST).unwrap_or(0),
            devices.as_mut_ptr(),
            &raw mut count,
        )
    };
    if listed == 0 {
        return Err(functions.egl_failure("listing the cards"));
    }
    let listed = usize::try_from(count).unwrap_or(0).min(MOST);
    let device = devices[..listed]
        .iter()
        .copied()
        .find(|device| {
            let mut number = -1;
            // SAFETY: the device was listed by EGL; a device that has no
            // number of CUDA says so and writes nothing.
            let known =
                unsafe { (functions.query_device)(*device, EGL_CUDA_DEVICE_NV, &raw mut number) };
            known != 0 && number == isize::try_from(ordinal).unwrap_or(-1)
        })
        .ok_or(CardError::NoDisplay)?;
    let no_attributes = [EGL_NONE];
    // SAFETY: the device was listed by EGL, and the attributes end with
    // EGL_NONE.
    let display =
        unsafe { (functions.display_of)(EGL_PLATFORM_DEVICE, device, no_attributes.as_ptr()) };
    if display.is_null() {
        return Err(functions.egl_failure("opening the card through EGL"));
    }
    Ok(display)
}
