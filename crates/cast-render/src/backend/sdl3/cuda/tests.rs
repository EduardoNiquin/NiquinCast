//! Those that show a picture of the card need an NVIDIA card, and are run by
//! hand on a machine that has one:
//! `cargo test -p cast-render --all-features -- --ignored cuda`. They open
//! no window anyone sees.

use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use cast_frame::{Frame, FrameBuffer};
use libloading::Library;

use super::super::Sdl3Renderer;
use super::super::reset::tests::say_so;
use super::super::tests::{Bgr, InMemory, PLAIN, SDL};
use super::*;
use crate::Renderer;

const SIZE: Size = Size::new(64, 36);

/// A colour as a video stream holds it: brightness, then the blue and the
/// red difference of chroma.
type Yuv = [u8; 3];

/// Blue, green, red and white, as they are shown and as a stream holds them.
const QUARTERS: [(Bgr, Yuv); 4] = [
    ([255, 0, 0], [41, 240, 110]),
    ([0, 255, 0], [145, 54, 34]),
    ([0, 0, 255], [81, 90, 240]),
    ([255, 255, 255], [235, 128, 128]),
];

/// The middles of the quarters of a window of `SIZE`, in the order of
/// [`QUARTERS`].
const MIDDLES: [(usize, usize); 4] = [(16, 9), (48, 9), (16, 27), (48, 27)];

/// A device whose context is a number nothing reads: for tests that never
/// reach the card.
fn no_card() -> GpuDevice {
    GpuDevice::new(0x1000, Arc::new(()))
}

/// A window that draws with OpenGL on the card and that nobody sees.
struct OnCard {
    renderer: Sdl3Renderer,
    /// Keeps the other tests away from SDL, until SDL has shut down.
    _alone: MutexGuard<'static, ()>,
}

impl OnCard {
    fn open() -> Self {
        Self::drawing_with(OPENGL)
    }

    /// The same, with another of SDL's renderers.
    fn drawing_with(renderer: &str) -> Self {
        let alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
        sdl3::hint::set("SDL_VIDEO_DRIVER", "offscreen");
        sdl3::hint::set("SDL_RENDER_DRIVER", renderer);
        Self {
            renderer: Sdl3Renderer::open_with_size("test", SIZE, PLAIN).unwrap(),
            _alone: alone,
        }
    }

    /// What the window draws of its picture, at the middle of each quarter.
    fn shown(&mut self) -> [Bgr; 4] {
        let Sdl3Renderer {
            canvas, picture, ..
        } = &mut self.renderer;
        // What was drawn is gone once it is presented.
        canvas
            .copy(&picture.as_ref().unwrap().texture, None, None)
            .unwrap();
        let drawn = canvas.read_pixels(None).unwrap();
        let drawn = drawn
            .convert_format(sdl3::pixels::PixelFormat::BGRX32)
            .unwrap();
        let pitch = usize::try_from(drawn.pitch()).unwrap();
        drawn.with_lock(|pixels| {
            MIDDLES.map(|(x, y)| {
                let pixel = &pixels[y * pitch + x * 4..];
                [pixel[0], pixel[1], pixel[2]]
            })
        })
    }
}

/// Memory of the card, freed when this goes.
struct Memory {
    device: GpuDevice,
    address: u64,
    cuda: Library,
}

impl Drop for Memory {
    #[allow(unsafe_code, reason = "CUDA is reached only through unsafe calls")]
    fn drop(&mut self) {
        // SAFETY: the memory was allocated in this context by `on_card` and
        // is freed once.
        unsafe {
            in_context(&self.cuda, &self.device, || {
                let free = self
                    .cuda
                    .get::<unsafe extern "C" fn(u64) -> c_int>(b"cuMemFree_v2\0")
                    .unwrap();
                assert_eq!(free(self.address), 0);
            });
        }
    }
}

/// Does `work` with the context of `device` current on this thread.
///
/// # Safety
///
/// `cuda` is the CUDA driver, and the context of `device` is alive.
#[allow(unsafe_code, reason = "CUDA is reached only through unsafe calls")]
unsafe fn in_context<T>(cuda: &Library, device: &GpuDevice, work: impl FnOnce() -> T) -> T {
    type Context = *mut std::ffi::c_void;
    // SAFETY: the functions have the signatures `cuda.h` gives them, and the
    // context is alive, as the caller promises.
    unsafe {
        let push = cuda
            .get::<unsafe extern "C" fn(Context) -> c_int>(b"cuCtxPushCurrent_v2\0")
            .unwrap();
        let pop = cuda
            .get::<unsafe extern "C" fn(*mut Context) -> c_int>(b"cuCtxPopCurrent_v2\0")
            .unwrap();
        assert_eq!(push(ptr::with_exposed_provenance_mut(device.context())), 0);
        let done = work();
        let mut popped = ptr::null_mut();
        assert_eq!(pop(&raw mut popped), 0);
        done
    }
}

/// A frame of `SIZE` in memory of `device`, as a decoder makes one, with a
/// colour of `colors` in each quarter.
#[allow(unsafe_code, reason = "CUDA is reached only through unsafe calls")]
fn on_card(device: &GpuDevice, colors: [Yuv; 4]) -> Frame {
    const PITCH: usize = 256;
    let (width, height) = (64, 36);
    let mut pixels = vec![0; PITCH * (height + height / 2)];
    for y in 0..height {
        for x in 0..width {
            let [luma, blue, red] = colors[y / (height / 2) * 2 + x / (width / 2)];
            pixels[y * PITCH + x] = luma;
            pixels[(height + y / 2) * PITCH + x] = if x % 2 == 0 { blue } else { red };
        }
    }
    // SAFETY: the functions have the signatures `cuda.h` gives them, the
    // context is current for both, and as much is copied as was allocated.
    let memory = unsafe {
        let cuda = Library::new("libcuda.so.1").unwrap();
        let mut address = 0;
        in_context(&cuda, device, || {
            let allocate = cuda
                .get::<unsafe extern "C" fn(*mut u64, usize) -> c_int>(b"cuMemAlloc_v2\0")
                .unwrap();
            let upload = cuda
                .get::<unsafe extern "C" fn(u64, *const u8, usize) -> c_int>(b"cuMemcpyHtoD_v2\0")
                .unwrap();
            assert_eq!(allocate(&raw mut address, pixels.len()), 0);
            assert_eq!(upload(address, pixels.as_ptr(), pixels.len()), 0);
        });
        Memory {
            device: device.clone(),
            address,
            cuda,
        }
    };
    let address = memory.address;
    let layout = GpuLayout::Nv12 {
        chroma: address + u64::try_from(height * PITCH).unwrap(),
    };
    let picture = GpuPicture::new(device.clone(), layout, address, PITCH, Box::new(memory));
    Frame::from_gpu(SIZE, picture, Duration::ZERO).unwrap()
}

/// Asserts that the quarters show the colours `expected`, as near as the
/// arithmetic of a card comes.
fn assert_close(shown: [Bgr; 4], expected: [Bgr; 4]) {
    let close = shown
        .iter()
        .flatten()
        .zip(expected.iter().flatten())
        .all(|(&shown, &expected)| shown.abs_diff(expected) <= 4);
    assert!(close, "{shown:?} is shown for {expected:?}");
}

#[test]
fn the_rows_of_chroma_are_half_as_many_and_as_long_rounded_up_to_pairs() {
    let layout = GpuLayout::Nv12 { chroma: 0xB000 };
    let picture = GpuPicture::new(no_card(), layout, 0xA000, 128, Box::new(()));

    let planes = planes_of(&picture, Size::new(63, 35)).unwrap();

    assert_eq!(
        planes,
        [
            Rows {
                address: 0xA000,
                pitch: 128,
                len: 63,
                count: 35
            },
            Rows {
                address: 0xB000,
                pitch: 128,
                len: 64,
                count: 18
            },
        ]
    );
}

#[test]
fn a_window_that_draws_in_software_shares_no_card() {
    let window = InMemory::with_window(SIZE);

    assert!(window.gpu_device().is_none());
}

#[test]
fn a_screen_on_the_card_which_is_for_an_encoder_is_refused() {
    let mut window = InMemory::with_window(SIZE);
    let picture = GpuPicture::new(no_card(), GpuLayout::Rgbx, 0xA000, 256, Box::new(()));
    let frame = Frame::from_gpu(SIZE, picture, Duration::ZERO).unwrap();

    let refused = window.present(&frame);

    assert!(matches!(refused, Err(RenderError::Backend(_))));
}

#[test]
fn a_picture_that_cannot_be_read_is_left_out_for_a_while_after_a_reset() {
    let mut window = InMemory::with_window(SIZE);
    let picture = GpuPicture::new(no_card(), GpuLayout::Rgbx, 0xA000, 256, Box::new(()));
    let frame = Frame::from_gpu(SIZE, picture, Duration::ZERO).unwrap();
    window.present(&frame).unwrap_err();
    let before = window.presented;

    say_so(&window);

    // It counts, as every frame does that the window was handed.
    window.present(&frame).unwrap();
    assert_eq!(window.presented, before + 1);
}

/// Its textures are none that CUDA would be told of.
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_window_that_draws_with_another_interface_to_the_card_shares_none() {
    let window = OnCard::drawing_with("opengles2");

    assert!(window.renderer.gpu_device().is_none());
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_on_the_card_is_shown_without_leaving_it() {
    let mut window = OnCard::open();
    let device = window.renderer.gpu_device().expect("needs an NVIDIA card");
    let [blue, green, red, white] = QUARTERS;

    // Twice: the second goes where the first went.
    for turned in [[blue, green, red, white], [white, red, green, blue]] {
        let frame = on_card(&device, turned.map(|(_, yuv)| yuv));
        window.renderer.present(&frame).unwrap();
        drop(frame);

        assert_close(window.shown(), turned.map(|(bgr, _)| bgr));
        let Link(way) = &window.renderer.picture.as_ref().unwrap().link;
        assert!(matches!(way, Way::OnCard(_)));
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_in_another_context_than_the_windows_goes_through_memory() {
    let mut window = OnCard::open();
    let windows = window.renderer.gpu_device().expect("needs an NVIDIA card");
    let another = driver::device_of_opengl().unwrap();
    let colors = QUARTERS.map(|(_, yuv)| yuv);
    let black = [[16, 128, 128]; 4];

    window.renderer.present(&on_card(&windows, black)).unwrap();
    window.renderer.present(&on_card(&another, colors)).unwrap();

    assert_close(window.shown(), QUARTERS.map(|(bgr, _)| bgr));
    let Link(way) = &window.renderer.picture.as_ref().unwrap().link;
    assert!(matches!(way, Way::ThroughMemory(_)));
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_window_that_cannot_reach_the_card_shows_its_pictures_through_memory() {
    // The card is found through a window that draws on it, which is gone
    // when the other opens.
    let device = OnCard::open().renderer.gpu_device().unwrap();
    let mut window = InMemory::with_window(SIZE);

    window
        .present(&on_card(&device, QUARTERS.map(|(_, yuv)| yuv)))
        .unwrap();

    let shown = window.shown();
    assert_close(
        MIDDLES.map(|(x, y)| shown.at(x, y)),
        QUARTERS.map(|(bgr, _)| bgr),
    );
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_stream_that_changes_size_on_the_card_goes_on() {
    let mut window = OnCard::open();
    let device = window.renderer.gpu_device().expect("needs an NVIDIA card");
    let frame = on_card(&device, QUARTERS.map(|(_, yuv)| yuv));
    window.renderer.present(&frame).unwrap();
    // The top left quarter of the picture, as a stream of its own.
    let FrameBuffer::Gpu(whole) = frame.buffer() else {
        unreachable!("the frame was made on the card");
    };
    let quarter = GpuPicture::new(
        device.clone(),
        whole.layout(),
        whole.address(),
        whole.pitch(),
        Box::new(()),
    );
    let quarter = Frame::from_gpu(Size::new(32, 18), quarter, Duration::ZERO).unwrap();

    window.renderer.present(&quarter).unwrap();

    assert_close(window.shown(), [QUARTERS[0].0; 4]);
}
