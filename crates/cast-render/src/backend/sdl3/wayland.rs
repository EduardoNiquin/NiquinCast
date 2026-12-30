//! What a Wayland compositor says of the frames it showed, through its
//! protocol for it (`wp_presentation`), which SDL does not use.
//!
//! It is asked on SDL's own connection, about the surface of SDL's window:
//! a request that comes before SDL hands a picture over is about that
//! picture. The answers come on a queue of their own. SDL reads the
//! connection whenever it looks for events, and what it reads for others it
//! leaves to them.

use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use rustix::time::{ClockId, clock_gettime};
use sdl3::render::WindowCanvas;
use sdl3::sys::properties::SDL_GetPointerProperty;
use sdl3::sys::video::{
    SDL_GetWindowProperties, SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER,
    SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER,
};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::presentation_time::client::wp_presentation::{self, WpPresentation};
use wayland_protocols::wp::presentation_time::client::wp_presentation_feedback::{
    self, WpPresentationFeedback,
};

use super::pacing::Refreshes;
use super::screen::Screen;

/// How many pictures may wait for an answer at most. The compositor answers
/// within a few refreshes; one that does not is asked no more until it has,
/// and is then taken to say nothing.
const UNANSWERED_AT_MOST: u32 = 16;

/// Follows the pictures of a window to the screen, where a compositor of
/// Wayland says when it showed them.
#[derive(Debug)]
pub(super) struct Feedback(Option<Asking>);

/// A compositor that can be asked.
#[derive(Debug)]
struct Asking {
    presentation: WpPresentation,
    /// SDL's, which outlives this: whoever keeps it drops it before the
    /// window.
    surface: WlSurface,
    answers: EventQueue<Answers>,
    answered: Answers,
    /// How many pictures it was asked about, which numbers them.
    asked: u32,
    /// The number of the picture handed over last, if it was asked about.
    last: Option<u32>,
    /// Whether pictures went to the display directly when it last said.
    is_direct: Option<bool>,
}

/// What the compositor said.
#[derive(Debug, Default)]
struct Answers {
    /// Whether it dates pictures by the clock that `Instant` reads.
    dates_by_our_clock: bool,
    /// How many pictures it said something of.
    count: u32,
    /// What nobody took note of yet.
    new: Vec<Answer>,
}

/// What became of a picture.
#[derive(Debug, Clone, Copy)]
struct Answer {
    /// The number it was asked about by.
    picture: u32,
    /// When it was shown and how long a refresh lasts, or none if it never
    /// was: a newer one came first.
    shown: Option<(Instant, Duration)>,
    /// Whether the display read it from where it was drawn, without the
    /// compositor copying it.
    is_direct: bool,
}

impl Answer {
    /// Tells `screen` what became of the picture.
    fn tell(self, screen: &mut Screen) {
        if let Some((at, every)) = self.shown {
            screen.shown(self.picture, Some(at));
            screen.refreshing(Refreshes::new(at, every));
        } else {
            screen.left_out(self.picture);
        }
    }
}

impl Feedback {
    /// A compositor of Wayland shows every picture whole, whenever it is
    /// handed over: nothing has to wait for the display for that.
    pub(super) const IS_ALWAYS_WHOLE: bool = true;

    /// Finds out whether the system of the window of `canvas` can be asked.
    /// One of X11 cannot, nor can a compositor without the protocol.
    pub(super) fn of(canvas: &WindowCanvas) -> Self {
        let asking = Asking::of(canvas);
        tracing::debug!(
            is_told = asking.is_some(),
            "whether the compositor says when it shows a frame"
        );
        Self(asking)
    }

    /// Asks about the picture that SDL hands over next.
    pub(super) fn before_present(&mut self) {
        if let Some(asking) = &mut self.0 {
            asking.ask();
        }
    }

    /// The number of the picture that was handed over last, if the system
    /// was asked about it.
    pub(super) fn last_present(&self, _canvas: &WindowCanvas) -> Option<u32> {
        self.0.as_ref()?.last
    }

    /// Tells `screen` what the system has said since the last call.
    pub(super) fn tell(&mut self, _canvas: &WindowCanvas, screen: &mut Screen) {
        let Some(asking) = &mut self.0 else { return };
        if let Err(error) = asking.answers.dispatch_pending(&mut asking.answered) {
            // The connection is SDL's, and SDL says so if it is lost.
            tracing::debug!(%error, "the compositor no longer says when it shows a frame");
            self.0 = None;
            return;
        }
        for answer in asking.answered.new.drain(..) {
            answer.tell(screen);
            if answer.shown.is_some() && asking.is_direct != Some(answer.is_direct) {
                asking.is_direct = Some(answer.is_direct);
                let is_direct = answer.is_direct;
                tracing::info!(is_direct, "the frames of the window go to the display");
            }
        }
    }
}

impl Asking {
    fn of(canvas: &WindowCanvas) -> Option<Self> {
        let (connection, surface) = shared_with_sdl(canvas)?;
        let (globals, answers) = registry_queue_init::<Answers>(&connection).ok()?;
        // In its first version a compositor says that a display whose
        // refreshes come when a picture does has none to wait for.
        let presentation = globals.bind(&answers.handle(), 1..=1, ()).ok()?;
        Some(Self {
            presentation,
            surface,
            answers,
            answered: Answers::default(),
            asked: 0,
            last: None,
            is_direct: None,
        })
    }

    fn ask(&mut self) {
        self.last = None;
        if self.asked.wrapping_sub(self.answered.count) >= UNANSWERED_AT_MOST {
            return;
        }
        self.asked = self.asked.wrapping_add(1);
        self.last = Some(self.asked);
        self.presentation
            .feedback(&self.surface, &self.answers.handle(), self.asked);
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.presentation.destroy();
    }
}

impl Answers {
    fn take(&mut self, answer: Answer) {
        self.count = self.count.wrapping_add(1);
        self.new.push(answer);
    }
}

impl Dispatch<WpPresentation, ()> for Answers {
    fn event(
        said: &mut Self,
        _: &WpPresentation,
        event: wp_presentation::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            said.dates_by_our_clock = clk_id == ClockId::Monotonic as u32;
        }
    }
}

impl Dispatch<WpPresentationFeedback, u32> for Answers {
    fn event(
        said: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        &picture: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut is_direct = false;
        let shown = match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                flags,
                ..
            } => {
                is_direct = flags
                    .into_result()
                    .is_ok_and(|flags| flags.contains(wp_presentation_feedback::Kind::ZeroCopy));
                let seconds = u64::from(tv_sec_hi) << 32 | u64::from(tv_sec_lo);
                let at = Duration::new(seconds, tv_nsec);
                let every = Duration::from_nanos(refresh.into());
                let at = said.dates_by_our_clock.then(|| instant_of(at)).flatten();
                at.map(|at| (at, every))
            }
            wp_presentation_feedback::Event::Discarded => None,
            // Which display it was shown on.
            _ => return,
        };
        said.take(Answer {
            picture,
            shown,
            is_direct,
        });
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Answers {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// The connection and the surface of the window of `canvas`, if SDL draws it
/// on Wayland.
#[allow(
    unsafe_code,
    reason = "SDL hands out what it has of Wayland as raw pointers"
)]
fn shared_with_sdl(canvas: &WindowCanvas) -> Option<(Connection, WlSurface)> {
    // SAFETY: the window lives as long as its canvas. Its properties are
    // SDL's to keep.
    let properties = unsafe { SDL_GetWindowProperties(canvas.window().raw()) };
    // SAFETY: reads properties by their names, which end with a zero. A
    // window that is not on Wayland has none of them: null.
    let property = |name| unsafe { SDL_GetPointerProperty(properties, name, ptr::null_mut()) };
    let display: *mut c_void = property(SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER);
    let surface: *mut c_void = property(SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER);
    if display.is_null() || surface.is_null() {
        return None;
    }

    // SAFETY: SDL keeps a connection of libwayland-client under this name,
    // which it closes when its video ends: the renderer drops what is made
    // here before the window, and SDL after it.
    let backend = unsafe { Backend::from_foreign_display(display.cast()) };
    let connection = Connection::from_backend(backend);
    // SAFETY: under this name SDL keeps the surface of the window, made on
    // that connection and alive as long as the window is.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }.ok()?;
    let surface = WlSurface::from_id(&connection, id).ok()?;
    Some((connection, surface))
}

/// The moment at which the clock that `Instant` counts by read `reading`.
fn instant_of(reading: Duration) -> Option<Instant> {
    let now = Instant::now();
    let read = Duration::try_from(clock_gettime(ClockId::Monotonic)).ok()?;
    match read.checked_sub(reading) {
        Some(ago) => now.checked_sub(ago),
        None => now.checked_add(reading.checked_sub(read)?),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::{env, fs, thread};

    use cast_frame::{Frame, PixelFormat, Size};

    use super::super::{Opening, Pacing, Sdl3Renderer};
    use super::*;
    use crate::{OnScreen, Renderer};

    /// Says that this process is the one inside the compositor.
    const INSIDE: &str = "CAST_INSIDE_A_COMPOSITOR";
    const SOCKET: &str = "cast-test";
    const PATIENCE: Duration = Duration::from_secs(20);

    /// A compositor without a display, and out of reach of the desktop: it
    /// has a directory of its own for its sockets and no message bus.
    struct Compositor {
        process: Child,
        directory: PathBuf,
    }

    impl Compositor {
        fn start() -> Self {
            use std::os::unix::fs::PermissionsExt;

            let directory = env::temp_dir().join(format!("cast-kwin-{}", std::process::id()));
            fs::create_dir(&directory).unwrap();
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
            let process = cut_off(Command::new("kwin_wayland"), &directory)
                .args(["--virtual", "--no-lockscreen", "--no-global-shortcuts"])
                .args(["--socket", SOCKET])
                .spawn()
                .unwrap();
            let compositor = Self { process, directory };
            let started = Instant::now();
            while !compositor.directory.join(SOCKET).exists() {
                assert!(started.elapsed() < PATIENCE, "the compositor did not start");
                thread::sleep(Duration::from_millis(50));
            }
            compositor
        }
    }

    impl Drop for Compositor {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    /// Has `command` know of nothing but `directory`.
    fn cut_off(mut command: Command, directory: &Path) -> Command {
        command
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .env("HOME", directory)
            .env("XDG_RUNTIME_DIR", directory)
            .env("DBUS_SESSION_BUS_ADDRESS", "")
            // Mesa writes its cache on threads that only run when nothing
            // else does: on a busy machine the compositor ends when they do.
            .env("MESA_SHADER_CACHE_DISABLE", "true");
        command
    }

    /// Runs the test of this `name` once more, inside a compositor.
    fn inside_a_compositor(name: &str) {
        let compositor = Compositor::start();
        let (_, module) = module_path!().split_once("::").unwrap();

        let ended = cut_off(
            Command::new(env::current_exe().unwrap()),
            &compositor.directory,
        )
        .args([&format!("{module}::{name}"), "--exact", "--ignored"])
        .arg("--nocapture")
        .env("WAYLAND_DISPLAY", SOCKET)
        .env("SDL_VIDEO_DRIVER", "wayland")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .env(INSIDE, "1")
        .status()
        .unwrap();

        assert!(ended.success(), "it failed inside the compositor: {ended}");
    }

    /// It says that a picture was replaced as soon as it is, and that the one
    /// before it was shown only after the refresh that shows it.
    #[test]
    fn a_picture_replaced_while_the_one_before_it_is_on_its_way_hides_nothing_of_it() {
        const REFRESH: Duration = Duration::from_micros(16_667);
        let start = Instant::now();
        let mut screen = Screen::default();
        for picture in 1..=3 {
            screen.presented(picture.into(), Some(picture));
        }
        let answer = |picture, shown| Answer {
            picture,
            shown,
            is_direct: false,
        };

        answer(2, None).tell(&mut screen);
        answer(1, Some((start, REFRESH))).tell(&mut screen);

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!((shown.frame, shown.at), (1, start));
    }

    /// Shows a window of the desktop that the test starts, on no display:
    ///
    /// ```text
    /// cargo xtask hardware wayland
    /// ```
    #[test]
    #[ignore = "needs kwin_wayland, which it starts without a display"]
    fn a_compositor_says_when_it_showed_each_frame_and_when_the_next_is_due() {
        const FRAMES: u64 = 120;
        if env::var_os(INSIDE).is_none() {
            inside_a_compositor(
                "a_compositor_says_when_it_showed_each_frame_and_when_the_next_is_due",
            );
            return;
        }
        let opening = Opening {
            pacing: Pacing::Display,
            full_screen: false,
            report: false,
            way_out: "",
        };
        let mut window = Sdl3Renderer::open("test", opening).unwrap();
        let size = Size::new(640, 360);
        let started = Instant::now();
        let mut told = Vec::new();
        for frame in 1..=FRAMES {
            window.attend().unwrap();
            if let OnScreen::Told(Some(shown)) = window.on_screen()
                && told.last() != Some(&shown)
            {
                told.push(shown);
            }
            if let Some(handover) = window.next_handover(Instant::now()) {
                let wait = handover.saturating_duration_since(Instant::now());
                assert!(wait < Duration::from_millis(50), "{wait:?}");
                thread::sleep(wait);
            }
            let shade = frame.to_le_bytes()[0];
            let pixels = vec![shade; 640 * 360 * 4];
            let picture = Frame::from_packed(size, PixelFormat::Bgrx8, pixels, Duration::ZERO);
            window.present(&picture.unwrap()).unwrap();
        }

        // Some are still on their way, and a busy machine leaves some out. It
        // is far more than the half there was when two frames were handed over
        // for the same refresh.
        assert!(told.len() > 80, "told of {} frames", told.len());
        assert!(told.is_sorted_by(|a, b| a.frame < b.frame && a.at < b.at));
        assert!(told.iter().all(|shown| shown.at > started));
        assert!(window.next_handover(Instant::now()).is_some());
        // Each frame had a refresh of its own, rather than waiting for SDL.
        assert!(!window.sdl_waits);
    }
}
