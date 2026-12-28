//! A window that shows the stream, drawn with SDL3.
//!
//! The picture keeps its shape: it is scaled to the largest size that fits
//! in the window and centered, with black around it.
//!
//! The program chooses whether a frame waits for the display to refresh
//! before it is shown, whole, or is shown at once, where the screen may tear
//! ([`Pacing`]).
//!
//! Where SDL draws with an interface to the graphics card that a decoder
//! can share, a picture decoded there is shown without leaving it.
//!
//! Where the system says when the frames of a window reach the screen, the
//! window says so too ([`Renderer::on_screen`]).

#[cfg(target_os = "windows")]
mod d3d11;
#[cfg(not(target_os = "windows"))]
mod no_gpu;
#[cfg(not(target_os = "windows"))]
mod no_swap_chain;
mod pacing;
mod pointer;
mod screen;
#[cfg(target_os = "windows")]
mod swap_chain;

use std::error::Error;
use std::fmt;
use std::time::Instant;

use cast_frame::{Frame, FrameBuffer, GpuDevice, Place, Size};
use sdl3::EventPump;
use sdl3::event::{Event, WindowEvent};
use sdl3::mouse::MouseUtil;
use sdl3::pixels::Color;
use sdl3::render::{Texture, TextureAccess, WindowCanvas};
use sdl3::sys::render::{
    SDL_LOGICAL_PRESENTATION_LETTERBOX, SDL_RENDERER_VSYNC_DISABLED, SDL_SetRenderVSync,
};

#[cfg(target_os = "windows")]
use self::d3d11 as gpu;
#[cfg(not(target_os = "windows"))]
use self::no_gpu as gpu;
#[cfg(not(target_os = "windows"))]
use self::no_swap_chain as swap_chain;
use self::pacing::Drawing;
use self::pointer::Pointer;
use self::screen::Screen;
use crate::{OnScreen, RenderError, Renderer, SurfaceState};

/// Size of the window when it opens, in the units of the desktop.
const INITIAL_SIZE: Size = Size::new(1280, 720);

/// What surrounds a picture that does not fill the window.
const SURROUND: Color = Color::RGB(0, 0, 0);

/// Shows frames in a window of the desktop, and their caption in its title
/// bar.
///
/// The window is black until the first frame arrives, and closes when the
/// renderer is dropped.
pub struct Sdl3Renderer {
    /// What the title bar says before any caption.
    title: String,
    /// What the window shows, once a frame has arrived.
    picture: Option<Picture>,
    canvas: WindowCanvas,
    events: EventPump,
    /// Set once the user has asked for the window to close.
    closed: bool,
    /// How many frames were presented.
    presented: u64,
    /// When they reached the screen.
    screen: Screen,
    /// Whether frames wait for the display.
    pacing: Pacing,
    /// How long presenting a frame took of late.
    drawing: Drawing,
    /// Where the pointer is.
    pointer: Pointer,
    mouse: MouseUtil,
}

/// When a frame that is presented reaches the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// At the next refresh of the display, whole: the screen never shows
    /// parts of two frames. Presenting waits, for up to a refresh, while
    /// the frame before is still to reach the screen. Where the system
    /// says when the display refreshes, the window names the moment to
    /// present the next frame, just before a refresh
    /// ([`Renderer::next_handover`]), and a frame presented then does not
    /// wait.
    Display,
    /// At once, also halfway through a refresh, where the system lets it:
    /// the screen may show the top of one frame above the bottom of the
    /// one before. Presenting never waits for the display.
    Immediate,
}

/// A frame as the graphics hardware holds it.
struct Picture {
    /// Made by the canvas of the renderer that holds this picture.
    texture: Texture,
    size: Size,
    layout: Layout,
}

/// How the pixels of a picture lie in its texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Packed: blue, green, red and a byte that is not shown.
    Bgrx,
    /// Three planes: brightness, and two of colour at half the size.
    Yuv420,
    /// Two planes: brightness, and the two of colour woven into one at
    /// half the size. Filled on the graphics card.
    Nv12,
}

impl Sdl3Renderer {
    /// Opens a window with `title` in its title bar, which shows frames as
    /// `pacing` says.
    ///
    /// Must be called on the first thread of the program, which is where
    /// systems expect their windows to live.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when there is no display to open a window
    /// on, or SDL cannot draw on it.
    pub fn open(title: &str, pacing: Pacing) -> Result<Self, RenderError> {
        Self::open_with_size(title, INITIAL_SIZE, pacing)
    }

    fn open_with_size(title: &str, size: Size, pacing: Pacing) -> Result<Self, RenderError> {
        // What an interrupt does is for the program to decide. SDL would
        // turn it into a request to close the window instead.
        sdl3::hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
        // A decoder may decode on the device the window draws with, from a
        // thread of its own. See `gpu_device`.
        sdl3::hint::set("SDL_RENDER_DIRECT3D_THREADSAFE", "1");

        let sdl = sdl3::init().map_err(backend)?;
        let video = sdl.video().map_err(backend)?;
        let window = video
            .window(title, size.width, size.height)
            .resizable()
            // One pixel of the picture per pixel of the screen, also where
            // the desktop is scaled.
            .high_pixel_density()
            .build()
            .map_err(backend)?;
        let canvas = sdl3::render::create_renderer(window, None).map_err(backend)?;
        pace(&canvas, pacing)?;
        let events = sdl.event_pump().map_err(backend)?;
        tracing::info!(
            driver = video.current_video_driver(),
            ?pacing,
            "window opened"
        );

        let mut renderer = Self {
            title: title.to_owned(),
            picture: None,
            canvas,
            events,
            closed: false,
            presented: 0,
            screen: Screen::default(),
            pacing,
            drawing: Drawing::default(),
            pointer: Pointer::default(),
            mouse: sdl.mouse(),
        };
        renderer.draw()?;
        Ok(renderer)
    }

    /// The graphics card the window draws with, for a decoder to decode on,
    /// so that what it decodes is shown without leaving the card.
    ///
    /// None where SDL draws with an interface to the card that a decoder
    /// cannot share. The device may be used from any thread.
    #[must_use]
    pub fn gpu_device(&self) -> Option<GpuDevice> {
        gpu::device(&self.canvas)
    }

    /// A picture that can hold `frame`, with nothing of it drawn yet.
    fn picture_for(&mut self, frame: &Frame) -> Result<Picture, RenderError> {
        let size = frame.size();
        let layout = Layout::of(frame.buffer());
        // From here on SDL scales what is drawn to the window, whatever
        // size either has, and keeps the shape of the picture. Done before
        // the texture is made, so that a failure leaves no texture behind.
        self.canvas
            .set_logical_size(size.width, size.height, SDL_LOGICAL_PRESENTATION_LETTERBOX)
            .map_err(backend)?;
        let texture = self
            .canvas
            .create_texture(
                layout.texture_format(),
                layout.access(),
                size.width,
                size.height,
            )
            .map_err(backend)?;
        Ok(Picture {
            texture,
            size,
            layout,
        })
    }

    /// Paints the window: the picture, if there is one, surrounded by black.
    fn draw(&mut self) -> Result<(), RenderError> {
        self.canvas.set_draw_color(SURROUND);
        self.canvas.clear();
        if let Some(picture) = &self.picture {
            self.canvas
                .copy(&picture.texture, None, None)
                .map_err(backend)?;
        }
        if self.canvas.present() {
            Ok(())
        } else {
            Err(backend(sdl3::get_error()))
        }
    }
}

impl Renderer for Sdl3Renderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let started = Instant::now();
        let picture = match self.picture.take() {
            Some(picture) if picture.holds(frame) => picture,
            // The stream changed size, or this is its first frame.
            stale => {
                if let Some(stale) = stale {
                    free(stale.texture, &self.canvas);
                }
                self.picture_for(frame)?
            }
        };
        let picture = self.picture.insert(picture);
        match frame.buffer() {
            // A frame holds every row of its picture at this distance from
            // the one before, so SDL reads nothing beyond the buffer.
            FrameBuffer::Cpu(pixels) => picture
                .texture
                .update(None, pixels.data(), pixels.stride())
                .map_err(backend)?,
            // Each plane holds its rows one after the other, so a row is
            // as long as the plane is wide.
            FrameBuffer::Yuv420(planes) => {
                let chroma = columns(planes.chroma_size());
                picture
                    .texture
                    .update_yuv(
                        None,
                        planes.luma(),
                        columns(frame.size()),
                        planes.chroma_blue(),
                        chroma,
                        planes.chroma_red(),
                        chroma,
                    )
                    .map_err(backend)?;
            }
            FrameBuffer::Gpu(on_card) => gpu::copy(on_card, frame.size(), &picture.texture)?,
        }

        self.draw()?;
        self.drawing.drew(started.elapsed());
        self.presented += 1;
        self.screen
            .presented(self.presented, swap_chain::last_present(&self.canvas));
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        let mut stale = false;
        for event in self.events.poll_iter() {
            match event {
                Event::Quit { .. }
                | Event::Window {
                    win_event: WindowEvent::CloseRequested,
                    ..
                } => self.closed = true,
                // The system lost what the window showed, or the window
                // changed size: either way it has to be painted again.
                Event::Window {
                    win_event: WindowEvent::Exposed | WindowEvent::PixelSizeChanged(..),
                    ..
                } => stale = true,
                // In the pixels of the picture, which SDL knows how it has
                // scaled and moved. Before the first one there is nothing
                // to point at.
                Event::MouseMotion { .. } => {
                    if let Some(picture) = &self.picture
                        && let Some(Event::MouseMotion { x, y, .. }) =
                            event.get_converted_coords(&self.canvas)
                    {
                        let place = Place::at(x.into(), y.into(), picture.size);
                        self.pointer.moved_to(place);
                        self.mouse.show_cursor(self.pointer.is_shown());
                    }
                }
                _ => {}
            }
        }
        if stale {
            self.draw()?;
        }

        Ok(if self.closed {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn caption(&mut self, caption: &str) -> Result<(), RenderError> {
        let title = format!("{} \u{b7} {caption}", self.title);
        self.canvas.window().set_title(&title).map_err(backend)
    }

    fn pointer(&mut self) -> Option<Place> {
        self.pointer.take()
    }

    fn hide_pointer(&mut self, hidden: bool) {
        self.pointer.hide(hidden);
        self.mouse.show_cursor(self.pointer.is_shown());
    }

    fn on_screen(&mut self) -> OnScreen {
        if let Some(statistics) = swap_chain::statistics(&self.canvas) {
            self.screen.observe(statistics);
        }
        self.screen.on_screen()
    }

    fn next_handover(&mut self, now: Instant) -> Option<Instant> {
        match self.pacing {
            Pacing::Display => self.drawing.handover(now, self.screen.refreshes()?),
            Pacing::Immediate => None,
        }
    }
}

impl fmt::Debug for Sdl3Renderer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sdl3Renderer")
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl Picture {
    /// Whether `frame` can be drawn into this picture as it is.
    fn holds(&self, frame: &Frame) -> bool {
        self.size == frame.size() && self.layout == Layout::of(frame.buffer())
    }
}

/// Frees `texture`, which the canvas `maker` made.
///
/// The bindings free a texture together with its renderer. A stream that
/// changes size again and again would pile them up until the window closes.
#[allow(
    unsafe_code,
    reason = "the bindings free a texture before its renderer only through an unsafe call"
)]
fn free(texture: Texture, _maker: &WindowCanvas) {
    // SAFETY: destroying a texture requires its renderer to be alive, which
    // the reference to its canvas shows. The texture is consumed here, so
    // nothing uses it afterwards.
    unsafe { texture.destroy() };
}

/// Tells the renderer of `canvas` whether to wait for the display before it
/// shows what was drawn.
///
/// Where the system cannot wait for the display, SDL waits as long as a
/// refresh of it takes instead, so a window never shows frames faster than
/// its display does.
#[allow(
    unsafe_code,
    reason = "the bindings set whether a renderer waits for the display only through an unsafe call"
)]
fn pace(canvas: &WindowCanvas, pacing: Pacing) -> Result<(), RenderError> {
    let vsync = match pacing {
        // Every refresh: a frame is shown at the first one it can be.
        Pacing::Display => 1,
        Pacing::Immediate => SDL_RENDERER_VSYNC_DISABLED,
    };
    // SAFETY: the renderer lives as long as its canvas, which is borrowed.
    if unsafe { SDL_SetRenderVSync(canvas.raw(), vsync) } {
        Ok(())
    } else {
        Err(backend(sdl3::get_error()))
    }
}

/// The name SDL gives to a pixel layout.
impl Layout {
    fn of(buffer: &FrameBuffer) -> Self {
        match buffer {
            // The fourth byte is ignored: a frame is opaque, whatever it
            // holds.
            FrameBuffer::Cpu(_) => Self::Bgrx,
            FrameBuffer::Yuv420(_) => Self::Yuv420,
            FrameBuffer::Gpu(_) => Self::Nv12,
        }
    }

    /// The texture that holds such a picture.
    ///
    /// SDL takes the colours of a texture in planes to be BT.601 in
    /// limited range, which is what the planes of a frame hold.
    const fn texture_format(self) -> sdl3::pixels::PixelFormat {
        match self {
            Self::Bgrx => sdl3::pixels::PixelFormat::BGRX32,
            Self::Yuv420 => sdl3::pixels::PixelFormat::IYUV,
            Self::Nv12 => sdl3::pixels::PixelFormat::NV12,
        }
    }

    /// How the texture is filled: from memory every frame, or on the
    /// graphics card, which needs a texture the processor cannot write.
    const fn access(self) -> TextureAccess {
        match self {
            Self::Bgrx | Self::Yuv420 => TextureAccess::Streaming,
            Self::Nv12 => TextureAccess::Static,
        }
    }
}

/// The number of columns of `size`, as a length in memory.
fn columns(size: Size) -> usize {
    // A size that a frame has fits: its pixels are in memory.
    usize::try_from(size.width).unwrap_or(usize::MAX)
}

fn backend(error: impl Error + Send + Sync + 'static) -> RenderError {
    RenderError::Backend(Box::new(error))
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    use cast_frame::PixelFormat;

    use super::*;

    /// One blue, green, red pixel.
    type Bgr = [u8; 3];

    const BLACK: Bgr = [0, 0, 0];
    const BLUE: Bgr = [255, 0, 0];
    const GREEN: Bgr = [0, 255, 0];
    const RED: Bgr = [0, 0, 255];
    const WHITE: Bgr = [255, 255, 255];

    /// How long a refresh of a display lasts when the display does not say,
    /// as the one of the driver that keeps windows in memory does not: SDL
    /// takes it to refresh 60 times a second.
    const REFRESH: Duration = Duration::from_nanos(1_000_000_000 / 60);

    /// SDL belongs to one thread at a time, and each test runs on its own.
    pub(super) static SDL: Mutex<()> = Mutex::new(());

    /// A renderer whose window exists in memory only.
    struct InMemory {
        renderer: Sdl3Renderer,
        /// Keeps the other tests away from SDL. Declared after the renderer
        /// so that SDL has shut down by the time the next test may start.
        _alone: MutexGuard<'static, ()>,
    }

    impl InMemory {
        /// A window that shows each frame at once.
        fn with_window(size: Size) -> Self {
            Self::with_pacing(size, Pacing::Immediate)
        }

        fn with_pacing(size: Size, pacing: Pacing) -> Self {
            let alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
            sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
            sdl3::hint::set("SDL_RENDER_DRIVER", "software");
            Self {
                renderer: Sdl3Renderer::open_with_size("test", size, pacing).unwrap(),
                _alone: alone,
            }
        }
    }

    impl std::ops::Deref for InMemory {
        type Target = Sdl3Renderer;

        fn deref(&self) -> &Sdl3Renderer {
            &self.renderer
        }
    }

    impl std::ops::DerefMut for InMemory {
        fn deref_mut(&mut self) -> &mut Sdl3Renderer {
            &mut self.renderer
        }
    }

    /// A frame of `size` with one color in each quarter: top left, top
    /// right, bottom left, bottom right. Its rows are `padding` bytes apart
    /// beyond what their pixels need.
    fn quarters(size: Size, colors: [Bgr; 4], padding: usize) -> Frame {
        quarters_as(PixelFormat::Bgra8, size, colors, padding)
    }

    /// Like [`quarters`], in another pixel format.
    fn quarters_as(format: PixelFormat, size: Size, colors: [Bgr; 4], padding: usize) -> Frame {
        let width = usize::try_from(size.width).unwrap();
        let height = usize::try_from(size.height).unwrap();
        let stride = width * 4 + padding;

        let mut data = Vec::with_capacity(stride * height);
        for y in 0..height {
            for x in 0..width {
                let quarter = usize::from(y >= height / 2) * 2 + usize::from(x >= width / 2);
                data.extend_from_slice(&colors[quarter]);
                // Shown as opaque whatever this byte says.
                data.push(0);
            }
            // Nothing a renderer should ever show.
            data.extend(std::iter::repeat_n(0x77, padding));
        }
        Frame::from_cpu(size, format, stride, data, Duration::ZERO).unwrap()
    }

    /// A colour as a video stream holds it: brightness, then the blue and
    /// the red difference of chroma, in BT.601 and limited range.
    type Yuv = [u8; 3];

    const YUV_BLACK: Yuv = [16, 128, 128];
    const YUV_BLUE: Yuv = [41, 240, 110];
    const YUV_GREEN: Yuv = [145, 54, 34];
    const YUV_RED: Yuv = [81, 90, 240];
    const YUV_WHITE: Yuv = [235, 128, 128];

    /// A picture in planes of `size`, whose sides are even, with one colour
    /// in each quarter, as [`quarters`] has them.
    fn quarters_in_planes(size: Size, colors: [Yuv; 4]) -> Frame {
        let plane = |sample: usize, columns: u32, rows: u32| {
            let quarter = move |x: u32, y: u32| {
                usize::from(y >= rows / 2) * 2 + usize::from(x >= columns / 2)
            };
            (0..rows).flat_map(move |y| (0..columns).map(move |x| colors[quarter(x, y)][sample]))
        };
        let data = plane(0, size.width, size.height)
            .chain(plane(1, size.width / 2, size.height / 2))
            .chain(plane(2, size.width / 2, size.height / 2))
            .collect();
        Frame::from_yuv420(size, data, Duration::ZERO).unwrap()
    }

    /// Whether two colours are the same to the eye. Turning the colours of
    /// a video stream into those of a screen rounds.
    fn close(shown: Bgr, expected: Bgr) -> bool {
        shown
            .iter()
            .zip(expected)
            .all(|(&shown, expected)| shown.abs_diff(expected) <= 3)
    }

    /// What a window shows.
    struct Shown {
        width: usize,
        pitch: usize,
        pixels: Vec<u8>,
    }

    impl Shown {
        /// The color at `x`, `y`, counted from the top left of the window.
        fn at(&self, x: usize, y: usize) -> Bgr {
            assert!(x < self.width, "{x} is outside the window");
            let start = y * self.pitch + x * 4;
            [
                self.pixels[start],
                self.pixels[start + 1],
                self.pixels[start + 2],
            ]
        }
    }

    impl Sdl3Renderer {
        /// What the window shows right now.
        ///
        /// A renderer that draws in software draws on the surface of its
        /// window, so the surface is what a screen would show.
        fn shown(&self) -> Shown {
            let surface = self.canvas.window().surface(&self.events).unwrap();
            let surface = surface
                .convert_format(sdl3::pixels::PixelFormat::BGRX32)
                .unwrap();
            Shown {
                width: usize::try_from(surface.width()).unwrap(),
                pitch: usize::try_from(surface.pitch()).unwrap(),
                pixels: surface.with_lock(<[u8]>::to_vec),
            }
        }
    }

    #[test]
    fn a_caption_follows_the_title_and_replaces_the_one_before() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let title = |renderer: &InMemory| renderer.canvas.window().title();
        assert_eq!(title(&renderer), "test");

        renderer.caption("60 fps").unwrap();
        assert_eq!(title(&renderer), "test \u{b7} 60 fps");

        renderer.caption("59 fps").unwrap();
        assert_eq!(title(&renderer), "test \u{b7} 59 fps");
    }

    #[test]
    fn a_caption_that_no_title_bar_can_hold_is_an_error() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));

        let refused = renderer.caption("cut\0short");

        assert!(matches!(refused, Err(RenderError::Backend(_))));
    }

    #[test]
    fn a_window_without_a_frame_is_black() {
        let renderer = InMemory::with_window(Size::new(64, 36));

        let shown = renderer.shown();

        assert_eq!(shown.at(0, 0), BLACK);
        assert_eq!(shown.at(32, 18), BLACK);
        assert_eq!(shown.at(63, 35), BLACK);
    }

    #[test]
    fn a_frame_fills_a_window_of_its_shape() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let frame = quarters(Size::new(16, 9), [BLUE, GREEN, RED, WHITE], 0);

        renderer.present(&frame).unwrap();

        let shown = renderer.shown();
        assert_eq!(shown.at(8, 4), BLUE);
        assert_eq!(shown.at(56, 4), GREEN);
        assert_eq!(shown.at(8, 30), RED);
        assert_eq!(shown.at(56, 30), WHITE);
    }

    #[test]
    fn a_picture_in_planes_is_shown_in_the_colours_its_numbers_stand_for() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let colors = [YUV_BLUE, YUV_GREEN, YUV_RED, YUV_WHITE];
        let frame = quarters_in_planes(Size::new(16, 8), colors);

        renderer.present(&frame).unwrap();

        // Read as full range, white would be grey; read as BT.709, red
        // would have green in it.
        let shown = renderer.shown();
        let quarters = [(8, 4, BLUE), (56, 4, GREEN), (8, 30, RED), (56, 30, WHITE)];
        for (x, y, expected) in quarters {
            let shown = shown.at(x, y);
            assert!(
                close(shown, expected),
                "{shown:?} is shown for {expected:?}"
            );
        }
    }

    #[test]
    fn black_in_planes_is_black() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let frame = quarters_in_planes(Size::new(16, 8), [YUV_BLACK; 4]);

        renderer.present(&frame).unwrap();

        let shown = renderer.shown().at(32, 18);
        assert!(close(shown, BLACK), "{shown:?} is shown for black");
    }

    #[test]
    fn a_stream_that_changes_from_packed_pixels_to_planes_is_shown_as_each() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let packed = quarters(Size::new(16, 8), [RED; 4], 0);
        let planes = quarters_in_planes(Size::new(16, 8), [YUV_BLUE; 4]);

        renderer.present(&packed).unwrap();
        assert_eq!(renderer.shown().at(32, 18), RED);
        renderer.present(&planes).unwrap();

        let shown = renderer.shown().at(32, 18);
        assert!(close(shown, BLUE), "{shown:?} is shown for blue");
    }

    #[test]
    fn a_frame_of_another_shape_is_centered_with_black_around_it() {
        // A window twice as tall as the picture: a quarter of its height
        // stays black above the picture and another below it.
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let frame = quarters(Size::new(16, 8), [BLUE, GREEN, RED, WHITE], 0);

        renderer.present(&frame).unwrap();

        let shown = renderer.shown();
        assert_eq!(shown.at(32, 4), BLACK);
        assert_eq!(shown.at(8, 20), BLUE);
        assert_eq!(shown.at(56, 20), GREEN);
        assert_eq!(shown.at(8, 44), RED);
        assert_eq!(shown.at(56, 44), WHITE);
        assert_eq!(shown.at(32, 60), BLACK);
    }

    #[test]
    fn every_pixel_format_is_shown_in_its_colors() {
        for format in [PixelFormat::Bgra8, PixelFormat::Bgrx8] {
            let mut renderer = InMemory::with_window(Size::new(64, 36));
            let frame = quarters_as(format, Size::new(16, 9), [BLUE, GREEN, RED, WHITE], 0);

            renderer.present(&frame).unwrap();

            let shown = renderer.shown();
            assert_eq!(shown.at(8, 4), BLUE, "{format:?}");
            assert_eq!(shown.at(56, 4), GREEN, "{format:?}");
            assert_eq!(shown.at(8, 30), RED, "{format:?}");
            assert_eq!(shown.at(56, 30), WHITE, "{format:?}");
        }
    }

    #[test]
    fn the_padding_between_rows_is_not_shown() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let frame = quarters(Size::new(16, 9), [BLUE, GREEN, RED, WHITE], 12);

        renderer.present(&frame).unwrap();

        let shown = renderer.shown();
        assert_eq!(shown.at(8, 4), BLUE);
        assert_eq!(shown.at(56, 4), GREEN);
        assert_eq!(shown.at(8, 30), RED);
        assert_eq!(shown.at(56, 30), WHITE);
    }

    #[test]
    fn a_newer_frame_replaces_the_one_shown() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let size = Size::new(16, 9);

        renderer
            .present(&quarters(size, [BLUE, BLUE, BLUE, BLUE], 0))
            .unwrap();
        renderer
            .present(&quarters(size, [RED, RED, RED, RED], 0))
            .unwrap();

        assert_eq!(renderer.shown().at(32, 18), RED);
    }

    #[test]
    fn a_stream_that_changes_size_is_followed() {
        let mut renderer = InMemory::with_window(Size::new(64, 64));

        // First as wide as the window and half as tall, then the reverse.
        renderer
            .present(&quarters(Size::new(16, 8), [BLUE, BLUE, BLUE, BLUE], 0))
            .unwrap();
        renderer
            .present(&quarters(Size::new(8, 16), [RED, RED, RED, RED], 0))
            .unwrap();

        let shown = renderer.shown();
        assert_eq!(shown.at(4, 32), BLACK);
        assert_eq!(shown.at(32, 4), RED);
        assert_eq!(shown.at(32, 60), RED);
        assert_eq!(shown.at(60, 32), BLACK);
    }

    #[test]
    fn a_window_that_changes_size_is_painted_again() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let frame = quarters(Size::new(16, 9), [BLUE, GREEN, RED, WHITE], 0);
        renderer.present(&frame).unwrap();

        // Twice as tall: the picture now sits between two black bands.
        renderer.canvas.window_mut().set_size(64, 72).unwrap();
        renderer.attend().unwrap();

        let shown = renderer.shown();
        assert_eq!(shown.at(32, 4), BLACK);
        assert_eq!(shown.at(8, 22), BLUE);
        assert_eq!(shown.at(56, 50), WHITE);
        assert_eq!(shown.at(32, 68), BLACK);
    }

    /// How long it takes `renderer` to present `frames` frames, one right
    /// after the other.
    fn time_to_present(renderer: &mut Sdl3Renderer, frames: u32) -> Duration {
        let frame = quarters(Size::new(16, 9), [BLUE; 4], 0);
        let started = Instant::now();
        for _ in 0..frames {
            renderer.present(&frame).unwrap();
        }
        started.elapsed()
    }

    #[test]
    fn a_window_paced_to_the_display_shows_a_frame_a_refresh_at_most() {
        const FRAMES: u32 = 12;
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);

        let took = time_to_present(&mut renderer, FRAMES);

        // SDL waits as long as a refresh lasts for a display that this
        // driver does not have, so each frame is shown a refresh after the
        // one before at the soonest. It counts refreshes from a moment
        // before the test began, so the first two may come sooner.
        assert!(
            took >= (FRAMES - 2) * REFRESH,
            "{FRAMES} frames were presented in {took:?}"
        );
    }

    #[test]
    fn a_window_that_shows_frames_at_once_does_not_wait_for_the_display() {
        const FRAMES: u32 = 12;
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Immediate);

        let took = time_to_present(&mut renderer, FRAMES);

        // Pictures this small take far less than a refresh to show.
        assert!(
            took < (FRAMES - 2) * REFRESH,
            "{FRAMES} frames were presented in {took:?}"
        );
    }

    #[test]
    fn a_window_whose_system_does_not_say_when_frames_reach_the_screen_says_nothing() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));

        renderer
            .present(&quarters(Size::new(16, 9), [BLUE; 4], 0))
            .unwrap();

        assert_eq!(renderer.on_screen(), OnScreen::Untold);
    }

    #[test]
    fn a_window_whose_system_does_not_say_when_the_display_refreshes_takes_frames_at_once() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);

        renderer
            .present(&quarters(Size::new(16, 9), [BLUE; 4], 0))
            .unwrap();

        assert_eq!(renderer.next_handover(Instant::now()), None);
    }

    /// Tells `renderer` that its display refreshes every `REFRESH`, one of
    /// them at `at`, as a system that says so would.
    fn refreshing(renderer: &mut Sdl3Renderer, at: Instant) {
        for refresh in 0..2 {
            renderer.screen.observe(screen::Statistics {
                frame: 0,
                shown_at: 0,
                refresh,
                refreshed: at + refresh * REFRESH,
            });
        }
    }

    #[test]
    fn a_window_paced_to_the_display_takes_a_frame_just_before_a_refresh() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        let start = Instant::now();
        refreshing(&mut renderer, start);

        let handover = renderer.next_handover(start + REFRESH).unwrap();

        assert!(handover > start + REFRESH, "{handover:?}");
        assert!(handover < start + 2 * REFRESH, "{handover:?}");
    }

    #[test]
    fn a_window_that_shows_frames_at_once_takes_them_at_once() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Immediate);
        let start = Instant::now();
        refreshing(&mut renderer, start);

        assert_eq!(renderer.next_handover(start + REFRESH), None);
    }

    /// Moves the pointer to `x`, `y` in the window of `renderer`, and lets
    /// the window notice.
    fn point_at(renderer: &mut InMemory, x: f32, y: f32) {
        let events = sdl3::init().unwrap().event().unwrap();
        let moved = Event::MouseMotion {
            timestamp: 0,
            window_id: renderer.canvas.window().id(),
            which: 0,
            mousestate: sdl3::mouse::MouseState::from_sdl_state(0),
            x,
            y,
            xrel: 0.0,
            yrel: 0.0,
        };
        events.push_event(moved).unwrap();
        renderer.attend().unwrap();
    }

    #[test]
    fn the_pointer_is_where_the_picture_shows_what_is_under_it() {
        // The picture fills the middle of a window twice as tall, at four
        // times its size.
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(16, 8);
        point_at(&mut renderer, 32.0, 32.0);
        assert_eq!(renderer.pointer(), None, "there is no picture yet");
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();

        point_at(&mut renderer, 8.0, 20.0);
        assert_eq!(renderer.pointer(), Place::at(2.0, 1.0, size));
        assert_eq!(renderer.pointer(), None, "it has not moved since");

        // Of two moves the newest counts.
        point_at(&mut renderer, 0.0, 16.0);
        point_at(&mut renderer, 63.0, 47.0);
        assert_eq!(renderer.pointer(), Place::at(15.75, 7.75, size));

        point_at(&mut renderer, 32.0, 8.0);
        assert_eq!(renderer.pointer(), None, "it is above the picture");
    }

    #[test]
    fn a_pointer_that_is_hidden_is_so_over_the_picture_alone() {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(16, 8);
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();
        point_at(&mut renderer, 32.0, 32.0);
        assert!(renderer.mouse.is_cursor_showing());

        renderer.hide_pointer(true);
        assert!(!renderer.mouse.is_cursor_showing());
        point_at(&mut renderer, 32.0, 8.0);
        assert!(renderer.mouse.is_cursor_showing());
        point_at(&mut renderer, 32.0, 32.0);
        assert!(!renderer.mouse.is_cursor_showing());

        renderer.hide_pointer(false);
        assert!(renderer.mouse.is_cursor_showing());
    }

    #[test]
    fn a_window_stays_open_until_the_user_closes_it() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        // SDL is already running on this thread: this is one more handle to it.
        let events = sdl3::init().unwrap().event().unwrap();
        assert_eq!(renderer.attend().unwrap(), SurfaceState::Open);

        events.push_event(Event::Quit { timestamp: 0 }).unwrap();

        assert_eq!(renderer.attend().unwrap(), SurfaceState::Closed);
        // And it stays closed, with nothing new to say.
        assert_eq!(renderer.attend().unwrap(), SurfaceState::Closed);
    }
}
