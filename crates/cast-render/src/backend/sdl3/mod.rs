//! A window that shows the stream, drawn with SDL3.
//!
//! The picture keeps its shape: it is scaled to the largest size that fits
//! in the window and centered, with black around it. The window takes the
//! size of the first one, can cover the whole display, and draws the report
//! of the stream over the picture when it is asked to.
//!
//! Where the pointer of the host is no part of the picture, that of this
//! machine takes its looks while it moves it, and it is drawn over the
//! picture where something else does (ADR 0053).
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

mod ability;
mod command;
#[cfg(target_os = "linux")]
mod cuda;
mod cursor;
#[cfg(target_os = "windows")]
mod d3d11;
mod drawn_pointer;
mod fit;
mod full_screen;
mod held_mouse;
mod input;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod no_feedback;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod no_gpu;
mod notice;
mod pacing;
mod pads;
mod planes;
mod pointer;
mod refresh_rate;
mod report;
mod reset;
mod scale;
mod screen;
#[cfg(any(target_os = "windows", test))]
mod statistics;
#[cfg(target_os = "windows")]
mod swap_chain;
mod text;
mod title;
#[cfg(target_os = "linux")]
mod wayland;

use std::error::Error;
use std::ffi::CString;
use std::fmt;
use std::num::NonZeroU16;
use std::time::Instant;

use cast_frame::{Frame, FrameBuffer, GpuDevice, Input, PadSlot, PointerNews, Rumble, Size};
use sdl3::EventPump;
use sdl3::event::{Event, WindowEvent};
use sdl3::pixels::Color;
use sdl3::render::{Texture, TextureAccess, WindowCanvas};
use sdl3::sys::render::{
    SDL_LOGICAL_PRESENTATION_LETTERBOX, SDL_RENDERER_VSYNC_DISABLED, SDL_SetRenderVSync,
};

pub use self::ability::ability;
use self::command::Command;
#[cfg(target_os = "linux")]
use self::cuda as gpu;
use self::cursor::Cursor;
#[cfg(target_os = "windows")]
use self::d3d11 as gpu;
use self::drawn_pointer::DrawnPointer;
use self::fit::Fit;
use self::full_screen::SystemKeys;
use self::held_mouse::HeldMouse;
use self::input::Doings;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use self::no_feedback::Feedback;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use self::no_gpu as gpu;
use self::notice::Notice;
use self::pacing::{Handovers, Repaint};
use self::pads::Pads;
use self::pointer::Pointer;
use self::report::Report;
use self::reset::Reset;
use self::scale::Scale;
use self::screen::Screen;
#[cfg(target_os = "windows")]
use self::swap_chain::Feedback;
use self::title::Title;
#[cfg(target_os = "linux")]
use self::wayland::Feedback;
use crate::{OnScreen, RenderError, Renderer, SurfaceState};

/// How the desktop knows the window: by the name of the entry in its menu,
/// which is that of the interface, where it finds the icon.
const APP_ID: &str = "niquincast";

/// Size of the window until the first frame arrives, in the units of the
/// desktop.
const INITIAL_SIZE: Size = Size::new(1280, 720);

/// What surrounds a picture that does not fill the window.
const SURROUND: Color = Color::RGB(0, 0, 0);

/// Shows frames in a window of the desktop, and their caption in its title
/// bar and, when asked to, over the picture.
///
/// The window is black until the first frame arrives, and closes when the
/// renderer is dropped. With Ctrl, Alt and Shift held, F has it cover the
/// display or no longer, S shows the caption over the picture or hides it,
/// and Q closes it.
pub struct Sdl3Renderer {
    /// What the title bar says.
    title: Title,
    /// What the system draws where the pointer is. Declared before what
    /// keeps SDL running, which it has to go before.
    cursor: Cursor,
    /// What the window shows, once a frame has arrived.
    picture: Option<Picture>,
    /// The pointer of the host, where it is drawn over the picture.
    drawn_pointer: DrawnPointer,
    /// What the system says of the frames it showed. Declared before the
    /// canvas, whose window it is about.
    feedback: Feedback,
    canvas: WindowCanvas,
    /// Whether the graphics card has forgotten what it held.
    reset: Reset,
    events: EventPump,
    /// Set once the user has asked for the window to close.
    closed: bool,
    /// How many frames were presented.
    presented: u64,
    /// When they reached the screen.
    screen: Screen,
    /// Whether frames wait for the display.
    pacing: Pacing,
    /// When to hand over the next one.
    handovers: Handovers,
    /// Whether SDL waits for the display before it shows what was drawn.
    sdl_waits: bool,
    /// What the user did to the picture.
    doings: Doings,
    /// The gamepads of this machine.
    pads: Pads,
    /// Which pointer is shown.
    pointer: Pointer,
    /// The mouse, which the window may hold for a program of the host.
    held_mouse: HeldMouse,
    /// Whether the window has taken the size of the stream.
    fit: Fit,
    /// The keys of the system, which the window may take for the host.
    system_keys: SystemKeys,
    /// The caption, as it is drawn over the picture.
    report: Report,
    /// What the user has to know, until there is a picture again.
    notice: Option<Notice>,
    /// What every notice ends with.
    way_out: &'static str,
}

/// How a window opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opening {
    /// When it shows the frames it is given.
    pub pacing: Pacing,
    /// Whether it covers the whole display.
    pub full_screen: bool,
    /// Whether it shows the caption over the picture.
    pub report: bool,
    /// What a notice ends with: that Ctrl+Alt+Shift+Q closes the window, in
    /// the language of its user. In one that covers the display nothing else
    /// says so.
    pub way_out: &'static str,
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

/// Whether the user sees a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Yes,
    /// It is opened to find out what a window can do here.
    No,
}

/// A frame as the graphics hardware holds it.
struct Picture {
    /// Made by the canvas of the renderer that holds this picture.
    texture: Texture,
    /// How pictures on the graphics card get into the texture.
    link: gpu::Link,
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
    /// Opens a window with `title` in its title bar, as `opening` says.
    ///
    /// Must be called on the first thread of the program, which is where
    /// systems expect their windows to live.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when there is no display to open a window
    /// on, or SDL cannot draw on it.
    pub fn open(title: &str, opening: Opening) -> Result<Self, RenderError> {
        Self::open_with_size(title, INITIAL_SIZE, opening)
    }

    fn open_with_size(title: &str, size: Size, opening: Opening) -> Result<Self, RenderError> {
        Self::open_as(Seen::Yes, title, size, opening)
    }

    fn open_as(seen: Seen, title: &str, size: Size, opening: Opening) -> Result<Self, RenderError> {
        // What an interrupt does is for the program to decide. SDL would
        // turn it into a request to close the window instead.
        sdl3::hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
        sdl3::hint::set("SDL_APP_ID", APP_ID);
        // A decoder may decode on the device the window draws with, from a
        // thread of its own. See `gpu_device`.
        sdl3::hint::set("SDL_RENDER_DIRECT3D_THREADSAFE", "1");

        let sdl = sdl3::init().map_err(backend)?;
        let video = sdl.video().map_err(backend)?;
        let mut window = video.window(title, size.width, size.height);
        window
            .resizable()
            // One pixel of the picture per pixel of the screen, also where
            // the desktop is scaled.
            .high_pixel_density();
        if opening.full_screen {
            window.fullscreen();
        }
        if seen == Seen::No {
            window.hidden();
        }
        let window = window.build().map_err(backend)?;
        let canvas = sdl3::render::create_renderer(window, None).map_err(backend)?;
        pace(&canvas, opening.pacing)?;
        let events = sdl.event_pump().map_err(backend)?;
        // A window without gamepads is worth no less.
        let gamepads = sdl.gamepad().inspect_err(|error| {
            tracing::warn!(%error, "the gamepads of this machine cannot be used");
        });
        tracing::info!(
            driver = video.current_video_driver(),
            ?opening,
            "window opened"
        );

        let mut renderer = Self {
            title: Title::new(title),
            cursor: Cursor::new(sdl.mouse()),
            picture: None,
            drawn_pointer: DrawnPointer::default(),
            feedback: Feedback::of(&canvas),
            canvas,
            reset: Reset::new(sdl.event().map_err(backend)?),
            events,
            closed: false,
            presented: 0,
            screen: Screen::default(),
            pacing: opening.pacing,
            handovers: Handovers::default(),
            sdl_waits: opening.pacing == Pacing::Display,
            doings: Doings::default(),
            pads: Pads::of(gamepads.ok()),
            pointer: Pointer::default(),
            held_mouse: HeldMouse::new(sdl.mouse()),
            fit: Fit::default(),
            system_keys: SystemKeys::default(),
            report: Report::new(opening.report),
            notice: None,
            way_out: opening.way_out,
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
        let made = match layout {
            Layout::Yuv420 => planes::texture_size(size),
            Layout::Bgrx | Layout::Nv12 => size,
        };
        let texture = self
            .canvas
            .create_texture(
                layout.texture_format(),
                layout.access(),
                made.width,
                made.height,
            )
            .map_err(backend)?;
        Ok(Picture {
            texture,
            link: gpu::Link::new(),
            size,
            layout,
        })
    }

    /// Has SDL wait for the display before it shows a frame where that is
    /// what keeps it whole.
    ///
    /// A system that shows every picture whole and says when the display
    /// refreshes needs none of that: a frame is handed over in time, and one
    /// that comes too late for its refresh is replaced by the next, where SDL
    /// would have the next wait behind it.
    fn wait_for_the_display_or_not(&mut self) -> Result<(), RenderError> {
        let waits = self.pacing == Pacing::Display
            && !(Feedback::IS_ALWAYS_WHOLE && self.screen.refreshes().is_some());
        if waits != self.sdl_waits {
            let pacing = if waits {
                Pacing::Display
            } else {
                Pacing::Immediate
            };
            pace(&self.canvas, pacing)?;
            self.sdl_waits = waits;
        }
        Ok(())
    }

    /// Has the system show the pointer of this machine as it is to be seen
    /// now, over the picture as large as it is shown now.
    fn show_pointer(&mut self) {
        if let Some(picture) = &self.picture {
            let scale = Scale::of(self.canvas.window(), picture.size);
            self.cursor.follow(&self.pointer.own(), scale);
        }
    }

    /// Holds the mouse in the window, or lets go of it, by whether a program
    /// of the host holds the pointer there now. The pointer comes out where
    /// the host says its own is, and is that of the hand from there on.
    fn hold_the_mouse(&mut self) {
        let Some(picture) = &self.picture else { return };
        let wanted = self.pointer.wants_the_mouse();
        let place = self
            .pointer
            .place()
            .filter(|_| self.held_mouse.is_held() && !wanted);
        let comes_out = place.is_some_and(|place| {
            self.held_mouse
                .comes_out_at(place, picture.size, &self.canvas)
        });
        if self.held_mouse.follow(wanted, &self.canvas) && comes_out {
            self.pointer.moved(true, Instant::now());
        }
    }

    /// Paints the window: the picture, if there is one, surrounded by black,
    /// and over it the pointer of the host and the notice, if there is one,
    /// or else the report, if they are to be shown.
    ///
    /// The system numbers a window that is painted again without a new frame
    /// as it does a frame, but nobody follows it to the screen: the frames
    /// counted are those of the stream.
    fn draw(&mut self) -> Result<(), RenderError> {
        self.canvas.set_draw_color(SURROUND);
        self.canvas.clear();
        if let Some(picture) = &self.picture {
            self.canvas
                .copy(
                    &picture.texture,
                    planes::shown_of(&picture.texture, picture.size),
                    None,
                )
                .map_err(backend)?;
            if let Some((shape, place)) = self.pointer.drawn() {
                self.drawn_pointer
                    .draw(&mut self.canvas, shape, place, picture.size)?;
            }
        }
        match &self.notice {
            Some(notice) => notice.draw(&mut self.canvas)?,
            None => self.report.draw(&mut self.canvas)?,
        }
        if self.handovers.repaint(Instant::now()) == Repaint::AnyTime {
            self.say_title()?;
        }
        self.feedback.before_present();
        if self.canvas.present() {
            self.pointer.is_drawn();
            self.report.is_drawn();
            Ok(())
        } else {
            Err(backend(sdl3::get_error()))
        }
    }

    /// Has the title bar say what it has to by now, if that is something new.
    fn say_title(&mut self) -> Result<(), RenderError> {
        if let Some(title) = self.title.take() {
            self.canvas.window().set_title(&title).map_err(backend)?;
        }
        Ok(())
    }

    /// Paints the window again for the pointer of the host and the report, and
    /// changes its title, where no frame has come at `now` for them to go with.
    ///
    /// Where the system says when the display refreshes, that is once a
    /// refresh goes without a frame, and at the moment that a frame would have
    /// been handed over. At any other the desktop would begin to put its picture
    /// together too soon for the next frame.
    fn catch_up_without_a_frame(&mut self, now: Instant) -> Result<(), RenderError> {
        let (is_to_be_painted, is_to_be_titled) = match self.handovers.repaint(now) {
            Repaint::NotNow => return Ok(()),
            Repaint::Now => (
                self.pointer.is_outdated() || self.report.is_outdated(),
                self.title.is_outdated(),
            ),
            Repaint::AnyTime => (
                self.pointer.is_overdue(now) || self.report.is_overdue(now),
                self.title.is_overdue(now),
            ),
        };
        if is_to_be_painted {
            self.draw()?;
        }
        if is_to_be_titled {
            self.say_title()?;
        }
        if is_to_be_painted || is_to_be_titled {
            self.handovers.painted();
        }
        Ok(())
    }

    /// Counts a frame that was presented, and follows it to the screen.
    ///
    /// One that was not drawn, as `is_drawn` says, counts too, as whoever handed
    /// it over counts it. But the system never had it, and what it says next is
    /// of another.
    fn count(&mut self, is_drawn: bool) {
        self.presented += 1;
        if is_drawn {
            self.handovers.handed_over(self.presented, Instant::now());
            self.screen
                .presented(self.presented, self.feedback.last_present(&self.canvas));
        }
    }

    /// Lets go of what the graphics card held for this window and has
    /// forgotten. It is made anew when it is drawn next.
    fn forget_what_the_card_held(&mut self) {
        if let Some(picture) = self.picture.take() {
            free(picture.into_texture(), &self.canvas);
        }
        self.drawn_pointer.forget(&self.canvas);
        self.screen.is_made_anew();
    }

    /// Shows `frame` in place of the picture before.
    fn show(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let picture = match self.picture.take() {
            Some(picture) if picture.holds(frame) => picture,
            // The stream changed size, or this is its first frame.
            stale => {
                if let Some(stale) = stale {
                    free(stale.into_texture(), &self.canvas);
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
            FrameBuffer::Yuv420(planes) => {
                planes::fill(&mut picture.texture, planes, frame.size())?;
            }
            FrameBuffer::Gpu(on_card) => {
                gpu::copy(on_card, frame.size(), &picture.texture, &mut picture.link)?;
            }
        }

        self.notice = None;
        self.wait_for_the_display_or_not()?;
        self.draw()
    }
}

impl Renderer for Sdl3Renderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let started = Instant::now();
        let mut shown = self.show(frame);
        let present = || {
            self.canvas.clear();
            // What comes of it is said by an event.
            let _ = self.canvas.present();
        };
        if shown.is_err() && self.reset.is_found_by(present, started) {
            self.forget_what_the_card_held();
            shown = self.show(frame);
        }
        let is_drawn = match shown {
            // The picture may be on the card as it was before, where nobody
            // can read it any more. Those after it are not.
            Err(error) if self.reset.excuses(started) => {
                let error = cast_core::app::chain(&error);
                tracing::debug!(error, "a frame was not shown: the card was reset");
                false
            }
            shown => shown.map(|()| true)?,
        };
        self.count(is_drawn);
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        let mut stale = false;
        let mut is_reset = false;
        self.doings.forget();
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
                Event::RenderDeviceReset { .. } => is_reset = true,
                event => {
                    // Once a press, however long the key is held.
                    if let Event::KeyDown {
                        scancode: Some(key),
                        keymod,
                        repeat: false,
                        ..
                    } = event
                    {
                        match Command::of(key, keymod) {
                            Some(Command::FullScreen) => {
                                full_screen::switch(self.canvas.window_mut());
                            }
                            Some(Command::Report) => self.report.switch(Instant::now()),
                            Some(Command::NextDisplay) => {
                                self.doings.add(Input::NextDisplay);
                            }
                            Some(Command::Close) => self.closed = true,
                            None => {}
                        }
                    }
                    self.pads.learn(&event, &mut self.doings);
                    let size = self.picture.as_ref().map(|picture| picture.size);
                    let is_held = self.held_mouse.is_held();
                    let is_over = self.doings.learn(&event, &self.canvas, size, is_held);
                    if let Some(is_over) = is_over {
                        self.pointer.moved(is_over, Instant::now());
                    }
                }
            }
        }
        if is_reset {
            self.reset.came(Instant::now());
            self.forget_what_the_card_held();
            stale = true;
        }
        if let Some(picture) = &self.picture {
            self.fit.follow(self.canvas.window_mut(), picture.size);
        }
        self.system_keys.follow(self.canvas.window_mut());
        self.hold_the_mouse();
        self.show_pointer();
        if stale {
            self.draw()?;
        }
        self.catch_up_without_a_frame(Instant::now())?;

        Ok(if self.closed {
            SurfaceState::Closed
        } else {
            SurfaceState::Open
        })
    }

    fn caption(&mut self, caption: &str) -> Result<(), RenderError> {
        // No title bar holds one with a zero in it.
        CString::new(caption).map_err(backend)?;
        let now = Instant::now();
        self.title.say(caption, now);
        self.report.say(caption, now);
        Ok(())
    }

    fn notice(&mut self, notice: &str) -> Result<bool, RenderError> {
        self.notice = Some(Notice::saying(notice, self.way_out));
        self.draw()?;
        Ok(true)
    }

    fn input(&mut self) -> Option<Input> {
        self.doings.next()
    }

    fn controls_host(&mut self, controls: bool) {
        self.pointer.controls_host(controls);
        self.hold_the_mouse();
        self.show_pointer();
        self.system_keys.reach_the_host(controls);
        self.pads.follow(controls, &mut self.doings);
    }

    fn rumble(&mut self, slot: PadSlot, rumble: Rumble) {
        self.pads.rumble(slot, rumble);
    }

    fn host_pointer(&mut self, news: PointerNews) {
        self.pointer.host(news, Instant::now());
        self.hold_the_mouse();
        self.show_pointer();
    }

    fn on_screen(&mut self) -> OnScreen {
        self.feedback.tell(&self.canvas, &mut self.screen);
        let on_screen = self.screen.on_screen();
        if let (OnScreen::Told(Some(shown)), Some(refreshes)) = (on_screen, self.screen.refreshes())
        {
            self.handovers.reached(shown, refreshes);
        }
        on_screen
    }

    fn next_handover(&mut self, now: Instant) -> Option<Instant> {
        if self.pacing == Pacing::Immediate {
            return None;
        }
        let refreshes = self.screen.refreshes()?;
        let handover = self.handovers.next(now, refreshes)?;
        if !self.title.is_long_overdue(now) {
            return Some(handover);
        }
        // No refresh went without a frame for long: the title takes this one.
        if let Err(error) = self.say_title() {
            tracing::debug!(%error, "the title bar does not say how the stream does");
        }
        self.handovers.painted();
        self.handovers.next(now, refreshes)
    }

    fn refresh_rate(&self) -> Option<NonZeroU16> {
        refresh_rate::of(self.canvas.window())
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

    /// The texture alone. What ties it to the graphics card goes here, which
    /// has to be before the texture does.
    fn into_texture(self) -> Texture {
        self.texture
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

    use cast_frame::{PixelFormat, Place, PointerShape};
    use sdl3::keyboard::{Keycode, Mod, Scancode};

    use super::pacing::Refreshes;
    use super::*;

    /// One blue, green, red pixel.
    pub(super) type Bgr = [u8; 3];

    const BLACK: Bgr = [0, 0, 0];
    const BLUE: Bgr = [255, 0, 0];
    const GREEN: Bgr = [0, 255, 0];
    pub(super) const RED: Bgr = [0, 0, 255];
    pub(super) const WHITE: Bgr = [255, 255, 255];

    /// How long a refresh of a display lasts when the display does not say,
    /// as the one of the driver that keeps windows in memory does not: SDL
    /// takes it to refresh 60 times a second.
    const REFRESH: Duration = Duration::from_nanos(1_000_000_000 / 60);

    /// A window that shows each frame at once, and nothing but frames.
    pub(super) const PLAIN: Opening = Opening {
        pacing: Pacing::Immediate,
        full_screen: false,
        report: false,
        way_out: "",
    };

    /// The vendor and the product of the gamepads that tests make up, which
    /// are kept free for that.
    pub(super) const MADE_UP_PAD: (u16, u16) = (0x1209, 0x0001);

    /// SDL belongs to one thread at a time, and each test runs on its own.
    pub(super) static SDL: Mutex<()> = Mutex::new(());

    /// A renderer whose window exists in memory only.
    pub(super) struct InMemory {
        renderer: Sdl3Renderer,
        /// Keeps the other tests away from SDL. Declared after the renderer
        /// so that SDL has shut down by the time the next test may start.
        _alone: MutexGuard<'static, ()>,
    }

    impl InMemory {
        /// A window of `size`, which it keeps, that shows each frame at
        /// once.
        pub(super) fn with_window(size: Size) -> Self {
            Self::with_pacing(size, Pacing::Immediate)
        }

        fn with_pacing(size: Size, pacing: Pacing) -> Self {
            let mut window = Self::opened(size, Opening { pacing, ..PLAIN });
            window.fit = Fit::done();
            window
        }

        /// A window as a program opens it, on a display of 1024 by 768.
        pub(super) fn opened(size: Size, opening: Opening) -> Self {
            let alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
            sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy");
            sdl3::hint::set("SDL_RENDER_DRIVER", "software");
            // What is plugged into this machine has no part in a test.
            let (vendor, product) = MADE_UP_PAD;
            sdl3::hint::set(
                "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT",
                &format!("{vendor:#06x}/{product:#06x}"),
            );
            Self {
                renderer: Sdl3Renderer::open_with_size("test", size, opening).unwrap(),
                _alone: alone,
            }
        }

        /// The number by which events name its window.
        pub(super) fn window_id(&self) -> u32 {
            self.renderer.canvas.window().id()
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
    pub(super) fn quarters(size: Size, colors: [Bgr; 4], padding: usize) -> Frame {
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
    pub(super) struct Shown {
        width: usize,
        pitch: usize,
        pixels: Vec<u8>,
    }

    impl Shown {
        /// The color at `x`, `y`, counted from the top left of the window.
        pub(super) fn at(&self, x: usize, y: usize) -> Bgr {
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
        pub(super) fn shown(&self) -> Shown {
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

        let before = Instant::now();
        renderer.caption("60 fps").unwrap();
        renderer.catch_up_without_a_frame(before).unwrap();
        assert_eq!(title(&renderer), "test", "it goes with a frame");
        let red = quarters(Size::new(16, 9), [RED; 4], 0);
        renderer.present(&red).unwrap();
        assert_eq!(title(&renderer), "test \u{b7} 60 fps");

        // Without one it does not wait for long.
        renderer.caption("59 fps").unwrap();
        let later = Instant::now() + Duration::from_millis(100);
        renderer.catch_up_without_a_frame(later).unwrap();
        assert_eq!(title(&renderer), "test \u{b7} 59 fps");
    }

    /// Has the display of `renderer` refresh from `start` on, and says when a
    /// frame is best handed over next.
    fn refreshing_from(renderer: &mut InMemory, start: Instant) -> Instant {
        let refreshes = Refreshes::new(start, 2 * REFRESH);
        renderer.screen.refreshing(refreshes);
        renderer.next_handover(start).unwrap()
    }

    #[test]
    fn a_window_waits_for_the_next_frame_before_it_is_painted_without_one() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        renderer.report.switch(Instant::now());
        renderer.caption("60 fps").unwrap();
        let title = |renderer: &InMemory| renderer.canvas.window().title();
        // By then all of it has waited for longer than it has patience.
        let start = Instant::now() + Duration::from_secs(1);
        let handover = refreshing_from(&mut renderer, start);

        let just_before = handover.checked_sub(Duration::from_nanos(1)).unwrap();
        renderer.catch_up_without_a_frame(just_before).unwrap();
        assert!(renderer.report.is_outdated());
        assert_eq!(title(&renderer), "test");

        renderer.catch_up_without_a_frame(handover).unwrap();
        assert!(!renderer.report.is_outdated());
        assert_eq!(title(&renderer), "test \u{b7} 60 fps");
        // The next refresh is taken: a frame has to be for the one after.
        assert!(renderer.next_handover(handover).unwrap() > handover);
    }

    #[test]
    fn a_window_that_no_frame_comes_for_is_painted_for_what_has_just_changed() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        // What is said from here on is said after the moment that is named.
        let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let handover = refreshing_from(&mut renderer, start);
        renderer.report.switch(Instant::now());
        renderer.catch_up_without_a_frame(handover).unwrap();
        assert!(!renderer.report.is_outdated());

        let handover = renderer.next_handover(handover).unwrap();
        let shape = PointerShape::new(Size::new(1, 1), (0, 0), vec![255; 4]).unwrap();
        renderer.host_pointer(PointerNews::Looks(shape));
        renderer.host_pointer(PointerNews::At(Place { x: 1, y: 2 }));
        assert!(renderer.pointer.is_outdated());
        renderer.catch_up_without_a_frame(handover).unwrap();
        assert!(!renderer.pointer.is_outdated());
    }

    #[test]
    fn a_title_alone_changes_once_no_frame_came_for_a_refresh() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        renderer.caption("60 fps").unwrap();
        let title = |renderer: &InMemory| renderer.canvas.window().title();
        let start = Instant::now() + Duration::from_secs(1);
        let handover = refreshing_from(&mut renderer, start);

        let just_before = handover.checked_sub(Duration::from_nanos(1)).unwrap();
        renderer.catch_up_without_a_frame(just_before).unwrap();
        assert_eq!(title(&renderer), "test");

        // It does not go with a frame, which it would make late.
        let red = quarters(Size::new(16, 9), [RED; 4], 0);
        renderer.present(&red).unwrap();
        assert_eq!(title(&renderer), "test");

        let handover = renderer.next_handover(handover).unwrap();
        renderer.catch_up_without_a_frame(handover).unwrap();
        assert_eq!(title(&renderer), "test \u{b7} 60 fps");
        let after = renderer.next_handover(handover).unwrap();
        assert!(after >= handover + REFRESH, "it has the refresh to itself");
    }

    #[test]
    fn a_title_that_waited_for_long_takes_a_refresh_from_the_frames() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        let title = |renderer: &InMemory| renderer.canvas.window().title();
        let start = Instant::now() + Duration::from_secs(20);
        let handover = refreshing_from(&mut renderer, start);
        assert_eq!(renderer.next_handover(start), Some(handover));

        renderer.caption("60 fps").unwrap();
        let after = renderer.next_handover(start).unwrap();

        assert_eq!(title(&renderer), "test \u{b7} 60 fps");
        assert_eq!(after, handover + 2 * REFRESH);
        // It has said it.
        assert_eq!(renderer.next_handover(after), Some(after));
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

    #[test]
    fn a_frame_lost_with_the_card_is_counted_and_not_looked_for_on_the_screen() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        renderer.screen.presented(0, Some(7));

        renderer.count(false);
        assert_eq!(renderer.presented, 1);
        assert_eq!(renderer.on_screen(), OnScreen::Told(None));

        // One that was drawn is, and nothing numbers those in memory.
        renderer.count(true);
        assert_eq!(renderer.presented, 2);
        assert_eq!(renderer.on_screen(), OnScreen::Untold);
    }

    /// Tells `renderer` that its display refreshes every `REFRESH`, one of
    /// them at `at`, as a system that says so would.
    fn refreshing(renderer: &mut Sdl3Renderer, at: Instant) {
        renderer
            .screen
            .refreshing(pacing::Refreshes::new(at + REFRESH, REFRESH));
    }

    #[test]
    fn a_window_paced_to_the_display_takes_a_frame_just_before_a_refresh() {
        let mut renderer = InMemory::with_pacing(Size::new(64, 36), Pacing::Display);
        let start = Instant::now();
        refreshing(&mut renderer, start);

        let handover = renderer.next_handover(start + REFRESH).unwrap();

        // Nothing is learned yet: a whole refresh before the next.
        assert!(handover >= start + REFRESH, "{handover:?}");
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
    pub(super) fn point_at(renderer: &mut InMemory, x: f32, y: f32) {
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

    /// Presses `key` with Ctrl, Alt and Shift held, and lets the window of
    /// `renderer` notice. `repeat` is what the system says of a key that
    /// was down already.
    pub(super) fn press(renderer: &mut InMemory, key: Scancode, repeat: bool) {
        let events = sdl3::init().unwrap().event().unwrap();
        let pressed = Event::KeyDown {
            timestamp: 0,
            window_id: renderer.canvas.window().id(),
            // Another letter than the key has on an American keyboard.
            keycode: Some(Keycode::X),
            scancode: Some(key),
            keymod: Mod::LCTRLMOD | Mod::LALTMOD | Mod::LSHIFTMOD,
            repeat,
            which: 0,
            raw: 0,
        };
        events.push_event(pressed).unwrap();
        renderer.attend().unwrap();
    }

    #[test]
    fn a_window_painted_again_has_shown_no_other_frame() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        let frame = quarters(Size::new(16, 9), [BLUE; 4], 0);
        renderer.present(&frame).unwrap();

        for _ in 0..3 {
            renderer.draw().unwrap();
        }
        renderer.present(&frame).unwrap();

        // The session counts them too, and goes by this when it is told
        // which of them reached the screen.
        assert_eq!(renderer.presented, 2);
    }

    #[test]
    fn a_window_is_closed_by_its_chord() {
        let mut renderer = InMemory::with_window(Size::new(64, 36));
        assert_eq!(renderer.attend().unwrap(), SurfaceState::Open);

        press(&mut renderer, Scancode::Q, false);

        assert_eq!(renderer.attend().unwrap(), SurfaceState::Closed);
    }

    #[test]
    fn the_pointer_is_where_the_picture_shows_what_is_under_it() {
        // The picture fills the middle of a window twice as tall, at four
        // times its size.
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(16, 8);
        let at = |x, y| Place::at(x, y, size).map(Input::Pointer);
        point_at(&mut renderer, 32.0, 32.0);
        assert_eq!(renderer.input(), None, "there is no picture yet");
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();

        point_at(&mut renderer, 8.0, 20.0);
        assert_eq!(renderer.input(), at(2.0, 1.0));
        assert_eq!(renderer.input(), None, "it has not moved since");

        point_at(&mut renderer, 63.0, 47.0);
        assert_eq!(renderer.input(), at(15.75, 7.75));

        point_at(&mut renderer, 32.0, 8.0);
        assert_eq!(renderer.input(), None, "it is above the picture");
    }

    #[test]
    fn a_pointer_that_is_hidden_is_so_over_the_picture_alone() {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(16, 8);
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();
        point_at(&mut renderer, 32.0, 32.0);
        assert!(renderer.cursor.seen().1);

        renderer.controls_host(true);
        assert!(!renderer.cursor.seen().1);
        point_at(&mut renderer, 32.0, 8.0);
        assert!(renderer.cursor.seen().1);
        point_at(&mut renderer, 32.0, 32.0);
        assert!(!renderer.cursor.seen().1);

        renderer.controls_host(false);
        assert!(renderer.cursor.seen().1);
    }

    /// A blue shape of `size` that points with the pixel at `hotspot`.
    fn blue(size: Size, hotspot: (u32, u32)) -> PointerNews {
        let pixels = usize::try_from(size.width * size.height).unwrap();
        let shape = PointerShape::new(size, hotspot, [0, 0, 255, 255].repeat(pixels));
        PointerNews::Looks(shape.unwrap())
    }

    /// The columns and rows of `renderer` that show blue, from the first to
    /// the last.
    fn where_blue_is(renderer: &InMemory, side: usize) -> Option<[usize; 4]> {
        let shown = renderer.shown();
        let blue: Vec<_> = (0..side * side)
            .map(|pixel| (pixel % side, pixel / side))
            .filter(|&(x, y)| shown.at(x, y) == BLUE)
            .collect();
        let (xs, ys) = (blue.iter().map(|at| at.0), blue.iter().map(|at| at.1));
        Some([xs.clone().min()?, xs.max()?, ys.clone().min()?, ys.max()?])
    }

    #[test]
    fn the_pointer_takes_the_looks_of_that_of_the_host_at_the_size_of_the_picture() {
        // The picture is shown at half its size.
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(128, 128);
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();
        renderer.controls_host(true);
        point_at(&mut renderer, 32.0, 32.0);
        assert_eq!(renderer.cursor.seen(), (None, false));

        renderer.host_pointer(blue(Size::new(24, 32), (0, 0)));
        assert_eq!(renderer.cursor.seen(), (Some(Size::new(12, 16)), true));
        // The window has no part in it.
        assert_eq!(where_blue_is(&renderer, 64), None);

        renderer.host_pointer(PointerNews::Unseen);
        assert!(!renderer.cursor.seen().1);
        renderer.host_pointer(blue(Size::new(8, 8), (0, 0)));
        assert_eq!(renderer.cursor.seen(), (Some(Size::new(4, 4)), true));

        // That of a window again, for one that only watches.
        renderer.controls_host(false);
        assert_eq!(renderer.cursor.seen(), (None, true));
    }

    #[test]
    fn a_pointer_that_something_else_moves_is_drawn_where_it_points() {
        // The picture fills the middle of a window twice as tall, at twice
        // its size: from 16 to 48 of its 64 rows.
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        let size = Size::new(32, 16);
        let picture = quarters(size, [RED; 4], 0);
        renderer.present(&picture).unwrap();
        let at = |x, y| PointerNews::At(Place::at(x, y, size).unwrap());

        renderer.host_pointer(blue(Size::new(4, 3), (1, 2)));
        renderer.host_pointer(at(10.0, 8.0));
        renderer.present(&picture).unwrap();
        // From 9 to 12 and from 6 to 8 of the picture.
        assert_eq!(where_blue_is(&renderer, 64), Some([18, 25, 28, 33]));

        // Without a frame, it is drawn once it has waited for one. What SDL
        // says of the new window is out of the way by then: that has it
        // painted again too.
        renderer.attend().unwrap();
        renderer.host_pointer(at(20.0, 8.0));
        std::thread::sleep(Duration::from_millis(30));
        renderer.attend().unwrap();
        assert_eq!(where_blue_is(&renderer, 64), Some([38, 45, 28, 33]));
        assert_eq!(renderer.presented, 2, "that was no frame");

        renderer.host_pointer(PointerNews::Unseen);
        renderer.present(&picture).unwrap();
        assert_eq!(where_blue_is(&renderer, 64), None);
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
