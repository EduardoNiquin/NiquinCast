//! What the swap chain of Windows says of the frames it showed, for SDL's
//! renderer that draws with Direct3D 11: the one it picks there.
//!
//! SDL makes a swap chain of the flip model, which keeps statistics of the
//! frames it shows also in a window: the number of the last frame shown,
//! the refresh that showed it, and the time of a refresh, on the counter
//! that `Instant` reads on Windows.

use std::ptr;
use std::time::{Duration, Instant};

use sdl3::render::WindowCanvas;
use sdl3::sys::properties::SDL_GetPointerProperty;
use sdl3::sys::render::{SDL_GetRendererProperties, SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FRAME_PRESENTATION_MODE, DXGI_FRAME_PRESENTATION_MODE_COMPOSED,
    DXGI_FRAME_PRESENTATION_MODE_OVERLAY, DXGI_FRAME_STATISTICS, DXGI_FRAME_STATISTICS_MEDIA,
    IDXGISwapChain1, IDXGISwapChainMedia,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::Interface;

use super::screen::Screen;
use super::statistics::{Counts, Statistics};

/// How often the swap chain is asked which way its frames go.
const WAY_ASKED_EVERY: Duration = Duration::from_secs(1);

/// Follows the pictures of a window to the screen by the statistics of its
/// swap chain.
#[derive(Debug)]
pub(super) struct Feedback {
    counts: Counts,
    /// Which way the frames went when it was asked last, and when that was.
    way: Option<DXGI_FRAME_PRESENTATION_MODE>,
    asked: Option<Instant>,
}

#[allow(
    clippy::unused_self,
    reason = "other systems keep what these say themselves"
)]
impl Feedback {
    /// A picture that does not wait for the display may be torn where
    /// nothing stands between the swap chain and the display.
    pub(super) const IS_ALWAYS_WHOLE: bool = false;

    pub(super) fn of(_canvas: &WindowCanvas) -> Self {
        Self {
            counts: Counts::default(),
            way: None,
            asked: None,
        }
    }

    /// The statistics are kept without being asked for.
    pub(super) const fn before_present(&mut self) {}

    /// The number of the picture that was handed over last, if the swap
    /// chain numbers them.
    pub(super) fn last_present(&self, canvas: &WindowCanvas) -> Option<u32> {
        last_present(canvas)
    }

    /// Tells `screen` what the statistics say now.
    pub(super) fn tell(&mut self, canvas: &WindowCanvas, screen: &mut Screen) {
        if let Some(statistics) = statistics(canvas) {
            self.counts.tell(statistics, screen);
        }
        self.follow_the_way(canvas);
    }

    /// Says in the log which way the frames go to the display, whenever that
    /// changes: one that the desktop composes is shown a refresh later than
    /// one that goes there directly (ADR 0077).
    fn follow_the_way(&mut self, canvas: &WindowCanvas) {
        let now = Instant::now();
        let is_due = |asked| now.saturating_duration_since(asked) >= WAY_ASKED_EVERY;
        if !self.asked.is_none_or(is_due) {
            return;
        }
        self.asked = Some(now);
        let way = way(canvas);
        if way.is_some() && way != self.way {
            tracing::info!(
                way = way.map(name_of),
                "the frames of the window go to the display"
            );
            self.way = way;
        }
    }
}

/// What the log calls a way to the display.
const fn name_of(way: DXGI_FRAME_PRESENTATION_MODE) -> &'static str {
    match way {
        DXGI_FRAME_PRESENTATION_MODE_COMPOSED => "composed by the desktop",
        DXGI_FRAME_PRESENTATION_MODE_OVERLAY => "a layer of the display",
        // Of the others Windows says that none is specified, or that
        // protected content failed: neither says which way.
        _ => "not known",
    }
}

/// The number the swap chain gave the frame it was last asked to present.
/// None when SDL draws with something else than Direct3D 11.
#[allow(
    unsafe_code,
    reason = "SDL hands out its swap chain as a raw pointer, and DXGI is reached through unsafe calls"
)]
fn last_present(canvas: &WindowCanvas) -> Option<u32> {
    let raw = raw_swap_chain(canvas);
    // SAFETY: what SDL keeps under this name is a swap chain of DXGI,
    // alive while its renderer is, which the canvas borrowed shows.
    let swap_chain = unsafe { IDXGISwapChain1::from_raw_borrowed(&raw) }?;
    // SAFETY: a call on a swap chain that is alive.
    unsafe { swap_chain.GetLastPresentCount() }.ok()
}

/// Which way the last frame the swap chain showed went to the display.
#[allow(
    unsafe_code,
    reason = "SDL hands out its swap chain as a raw pointer, and DXGI is reached through unsafe calls"
)]
fn way(canvas: &WindowCanvas) -> Option<DXGI_FRAME_PRESENTATION_MODE> {
    let raw = raw_swap_chain(canvas);
    // SAFETY: as in `last_present`.
    let swap_chain = unsafe { IDXGISwapChain1::from_raw_borrowed(&raw) }?;
    let media: IDXGISwapChainMedia = swap_chain.cast().ok()?;
    let mut said = DXGI_FRAME_STATISTICS_MEDIA::default();
    // SAFETY: a call on a swap chain that is alive; the statistics are
    // written where they are asked for.
    unsafe { media.GetFrameStatisticsMedia(&raw mut said) }.ok()?;
    Some(said.CompositionMode)
}

/// What the swap chain says now of the last frame it showed. None when it
/// says nothing now, as before its first refresh, or nothing at all.
#[allow(
    unsafe_code,
    reason = "SDL hands out its swap chain as a raw pointer, and DXGI is reached through unsafe calls"
)]
fn statistics(canvas: &WindowCanvas) -> Option<Statistics> {
    let raw = raw_swap_chain(canvas);
    // SAFETY: as in `last_present`.
    let swap_chain = unsafe { IDXGISwapChain1::from_raw_borrowed(&raw) }?;
    let mut said = DXGI_FRAME_STATISTICS::default();
    // SAFETY: a call on a swap chain that is alive; the statistics are
    // written where they are asked for.
    unsafe { swap_chain.GetFrameStatistics(&raw mut said) }.ok()?;
    if said.SyncQPCTime == 0 {
        // No refresh was timed yet.
        return None;
    }

    let (mut now, mut per_second) = (0, 0);
    // SAFETY: each counter is written where it is asked for.
    unsafe { QueryPerformanceCounter(&raw mut now) }.ok()?;
    let read = Instant::now();
    // SAFETY: as above.
    unsafe { QueryPerformanceFrequency(&raw mut per_second) }.ok()?;
    let refreshed = ticks_before(read, now.checked_sub(said.SyncQPCTime)?, per_second)?;
    Some(Statistics {
        frame: said.PresentCount,
        shown_at: said.PresentRefreshCount,
        refresh: said.SyncRefreshCount,
        refreshed,
    })
}

/// SDL's swap chain, or null where it has none.
#[allow(
    unsafe_code,
    reason = "SDL keeps its swap chain among properties read through unsafe calls"
)]
fn raw_swap_chain(canvas: &WindowCanvas) -> *mut std::ffi::c_void {
    // SAFETY: the renderer lives as long as its canvas. Its properties are
    // SDL's to keep.
    let properties = unsafe { SDL_GetRendererProperties(canvas.raw()) };
    // SAFETY: reads a property by its name, which ends with a zero. SDL
    // sets it again when it makes a new swap chain; a renderer that does
    // not draw with Direct3D 11 has none: null.
    unsafe {
        SDL_GetPointerProperty(
            properties,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
            ptr::null_mut(),
        )
    }
}

/// The moment a counter that reads `ticks_per_second` read `ticks` fewer
/// ticks than it did at `now`.
fn ticks_before(now: Instant, ticks: i64, ticks_per_second: i64) -> Option<Instant> {
    if ticks_per_second <= 0 {
        return None;
    }
    let nanos = i128::from(ticks) * 1_000_000_000 / i128::from(ticks_per_second);
    let distance = Duration::from_nanos(u64::try_from(nanos.unsigned_abs()).ok()?);
    if nanos >= 0 {
        now.checked_sub(distance)
    } else {
        now.checked_add(distance)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{MutexGuard, PoisonError};

    use cast_frame::{Frame, PixelFormat, Size};
    use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, IDXGIDevice1};
    use windows::core::BOOL;

    use super::super::tests::{PLAIN, SDL};
    use super::super::{Sdl3Renderer, full_screen};
    use super::*;
    use crate::Renderer;

    const MS: Duration = Duration::from_millis(1);

    /// A window that draws with Direct3D 11, on the card that draws in
    /// software, which every machine has.
    struct Window {
        renderer: Sdl3Renderer,
        /// Keeps the other tests away from SDL, until SDL has shut down:
        /// declared after the renderer, so dropped after it.
        _alone: MutexGuard<'static, ()>,
    }

    impl Window {
        fn open() -> Self {
            let alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
            sdl3::hint::set("SDL_VIDEO_DRIVER", "windows");
            sdl3::hint::set("SDL_RENDER_DRIVER", "direct3d11");
            sdl3::hint::set("SDL_RENDER_DIRECT3D11_WARP", "1");
            Self {
                renderer: Sdl3Renderer::open_with_size("test", Size::new(64, 64), PLAIN).unwrap(),
                _alone: alone,
            }
        }
    }

    fn frame() -> Frame {
        Frame::from_cpu(
            Size::new(16, 16),
            PixelFormat::Bgra8,
            64,
            vec![0; 64 * 16],
            Duration::ZERO,
        )
        .unwrap()
    }

    #[test]
    fn the_swap_chain_numbers_each_frame_it_is_asked_to_present() {
        let mut window = Window::open();
        let frame = frame();

        let mut numbers = Vec::new();
        for _ in 0..3 {
            window.renderer.present(&frame).unwrap();
            numbers.push(last_present(&window.renderer.canvas).unwrap());
        }

        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "{numbers:?}"
        );
    }

    /// What Windows asks of a window before it hands its pictures to the
    /// display itself, past the desktop's composition, as far as the
    /// program can see to it.
    #[test]
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    fn a_window_in_full_screen_flips_pictures_as_large_as_its_display() {
        let mut window = Window::open();
        let frame = frame();
        window.renderer.present(&frame).unwrap();
        let before = last_present(&window.renderer.canvas).unwrap();

        full_screen::switch(window.renderer.canvas.window_mut());
        window.renderer.attend().unwrap();
        window.renderer.present(&frame).unwrap();

        let canvas = &window.renderer.canvas;
        let display = canvas.window().get_display().unwrap().get_bounds().unwrap();
        let raw = raw_swap_chain(canvas);
        // SAFETY: as in `last_present`.
        let swap_chain = unsafe { IDXGISwapChain1::from_raw_borrowed(&raw) }.unwrap();
        // SAFETY: a call on a swap chain that is alive.
        let made = unsafe { swap_chain.GetDesc1() }.unwrap();
        assert_eq!(
            (made.Width, made.Height),
            (display.width(), display.height())
        );
        assert_eq!(made.SwapEffect, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL);
        // The display keeps its mode, and is not the program's alone.
        let mut exclusive = BOOL::default();
        // SAFETY: as above; the answer is written where it is asked for.
        unsafe { swap_chain.GetFullscreenState(Some(&raw mut exclusive), None) }.unwrap();
        assert!(!exclusive.as_bool());
        // The frames go on being numbered, and one at most waits.
        assert!(last_present(canvas).unwrap() > before);
        // SAFETY: as above.
        let device: IDXGIDevice1 = unsafe { swap_chain.GetDevice() }.unwrap();
        // SAFETY: a call on a device that is alive.
        assert_eq!(unsafe { device.GetMaximumFrameLatency() }.unwrap(), 1);
    }

    #[test]
    fn a_way_that_windows_does_not_specify_is_not_known() {
        use windows::Win32::Graphics::Dxgi::DXGI_FRAME_PRESENTATION_MODE_NONE as NONE;

        assert_eq!(name_of(NONE), "not known");
        assert_ne!(name_of(DXGI_FRAME_PRESENTATION_MODE_COMPOSED), "not known");
    }

    #[test]
    fn ticks_of_a_counter_are_dated_from_now() {
        let now = Instant::now() + 10 * MS;

        assert_eq!(ticks_before(now, 10_000, 10_000_000), now.checked_sub(MS));
        assert_eq!(ticks_before(now, -20_000, 10_000_000), Some(now + 2 * MS));
        assert_eq!(ticks_before(now, 0, 10_000_000), Some(now));
        assert_eq!(ticks_before(now, 1, 0), None);
    }
}
