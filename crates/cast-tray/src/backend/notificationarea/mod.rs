//! An icon in the notification area of the Windows taskbar.
//!
//! Windows tells a window of what happens at an icon, so a thread of its own
//! has one that is never seen. It draws the menu, too. Who comes is announced
//! by the icon as a notification, because Windows hides new icons behind an
//! arrow until their user takes them out.

mod shapes;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_USER, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, EndMenu, GetMessageW, GetSystemMetrics, HICON,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_NULL, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, PCWSTR, w};

use self::shapes::Halves;
use crate::{Icon, Labels, Seen, TrayError, Wish, picture};

const NAME: &str = "NiquinCast";
const CLASS: PCWSTR = w!("NiquinCastIcon");

/// What the window is told when something happens at the icon.
const AT_THE_ICON: u32 = WM_APP + 1;
/// What it is told when something else is to be seen.
const CHANGED: u32 = WM_APP + 2;

/// The icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// What can be chosen in the menu. Nothing is 0.
const OPEN: usize = 1;
const STOP: usize = 2;

/// How long the thread may take to put the icon away.
const PATIENCE: Duration = Duration::from_secs(1);

/// An icon in the notification area.
pub(super) struct AreaIcon {
    /// The window, as a number: a handle does not go between threads, though
    /// messages do.
    window: isize,
    shared: Arc<Shared>,
    /// Closed when the thread has ended.
    is_over: Receiver<()>,
}

/// What the thread of the window and the program both know.
struct Shared {
    said: Mutex<Said>,
    has_a_place: AtomicBool,
}

struct Said {
    seen: Seen,
    /// Whether it is still to be announced.
    is_news: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl AreaIcon {
    pub(super) fn shown(
        seen: &Seen,
        labels: Labels,
        wishes: Sender<Wish>,
    ) -> Result<Self, TrayError> {
        let shared = Arc::new(Shared {
            said: Mutex::new(Said {
                seen: seen.clone(),
                is_news: false,
            }),
            has_a_place: AtomicBool::new(false),
        });
        let (opened, window) = mpsc::channel();
        let (ended, is_over) = mpsc::channel::<()>();
        let of_the_window = Arc::clone(&shared);
        thread::Builder::new()
            .name("cast-icon".to_owned())
            .spawn(move || {
                let _ended = ended;
                match open_window(of_the_window, labels, wishes) {
                    Ok(window) => {
                        let _ = opened.send(Ok(window.0 as isize));
                        listen();
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                    }
                }
            })
            .map_err(|error| TrayError::Backend(error.into()))?;
        let window = window
            .recv()
            .map_err(|error| TrayError::Backend(error.into()))?
            .map_err(|error| TrayError::Backend(error.into()))?;
        Ok(Self {
            window,
            shared,
            is_over,
        })
    }

    fn tell(&self, message: u32) {
        tell(HWND(self.window as *mut _), message);
    }
}

impl Icon for AreaIcon {
    fn show(&mut self, seen: &Seen) {
        self.shared.lock().seen.clone_from(seen);
        self.tell(CHANGED);
    }

    fn announce(&mut self, seen: &Seen) {
        {
            let mut said = self.shared.lock();
            said.seen.clone_from(seen);
            said.is_news = true;
        }
        self.tell(CHANGED);
    }

    fn has_a_place(&self) -> bool {
        self.shared.has_a_place.load(Ordering::Relaxed)
    }
}

impl Drop for AreaIcon {
    fn drop(&mut self) {
        self.tell(WM_CLOSE);
        // Windows leaves the icon of a program that ended without a word
        // there until the pointer goes over it.
        let _ = self.is_over.recv_timeout(PATIENCE);
    }
}

/// What the thread of the window knows. Nothing keeps it borrowed while
/// Windows is asked for something that may call the window again.
struct Window {
    shared: Arc<Shared>,
    labels: Labels,
    wishes: Sender<Wish>,
    /// What is said to every window when the taskbar is there again.
    taskbar_created: u32,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// Opens the window that is never seen, of the thread this is called on, with
/// its icon.
fn open_window(
    shared: Arc<Shared>,
    labels: Labels,
    wishes: Sender<Wish>,
) -> windows::core::Result<HWND> {
    let instance = instance()?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(told),
        hInstance: instance,
        lpszClassName: CLASS,
        ..Default::default()
    };
    let taskbar_created = registered(&class);
    WINDOW.set(Some(Window {
        shared,
        labels,
        wishes,
        taskbar_created,
    }));
    let window = create_window(instance)?;
    add(window);
    Ok(window)
}

#[allow(unsafe_code, reason = "a call into Windows")]
fn instance() -> windows::core::Result<HINSTANCE> {
    // SAFETY: without a name it is this program, which stays loaded.
    unsafe { GetModuleHandleW(None) }.map(Into::into)
}

/// Makes `class` known, and returns the message that says that there is a new
/// taskbar.
#[allow(unsafe_code, reason = "calls into Windows")]
fn registered(class: &WNDCLASSW) -> u32 {
    // SAFETY: the class lives through the call, and what it points to for as
    // long as the program. That it was known before is no harm: it is the
    // same.
    unsafe { RegisterClassW(class) };
    // SAFETY: the name is a constant that ends with a zero.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// A window on its own and not one for messages alone, which is not told of a
/// new taskbar.
#[allow(unsafe_code, reason = "a call into Windows")]
fn create_window(instance: HINSTANCE) -> windows::core::Result<HWND> {
    // SAFETY: the class was registered by this program under a constant name,
    // and nothing is handed over to the window.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            CLASS,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Hands on what the window of this thread is told, until it is closed.
#[allow(unsafe_code, reason = "calls into Windows")]
fn listen() {
    let mut message = MSG::default();
    loop {
        // SAFETY: the message is ours to write to for the time of the call.
        let next = unsafe { GetMessageW(&raw mut message, None, 0, 0) };
        // Nothing for the end, and less for an error.
        if next.0 <= 0 {
            return;
        }
        // SAFETY: it is the message that was just written.
        unsafe { DispatchMessageW(&raw const message) };
    }
}

#[allow(unsafe_code, reason = "a call into Windows")]
fn tell(window: HWND, message: u32) {
    // SAFETY: nothing is pointed to. A window that is gone is an error, and
    // needs to be told nothing.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
}

/// What Windows calls for each message to the window.
#[allow(unsafe_code, reason = "what Windows calls, and calls into it")]
extern "system" fn told(window: HWND, message: u32, first: WPARAM, second: LPARAM) -> LRESULT {
    match message {
        AT_THE_ICON => {
            let [event, _] = halves(second.0.cast_unsigned());
            match u32::from(event) {
                NIN_SELECT | NIN_KEYSELECT => wish(Wish::Open(None)),
                WM_CONTEXTMENU => {
                    let [x, y] = halves(first.0).map(u16::cast_signed);
                    choose(window, x.into(), y.into());
                }
                _ => {}
            }
        }
        CHANGED => say(window),
        WM_CLOSE => {
            // SAFETY: it closes the menu of this thread, if there is one.
            let _ = unsafe { EndMenu() };
            notify(NIM_DELETE, &about(window));
            // SAFETY: this is the thread of the window.
            let _ = unsafe { DestroyWindow(window) };
        }
        // SAFETY: it only ends the messages of this thread.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        other if is_new_taskbar(other) => add(window),
        // SAFETY: the message is handed on as it came.
        _ => return unsafe { DefWindowProcW(window, message, first, second) },
    }
    LRESULT(0)
}

/// The lower and the upper 16 bits of the lower 32 of `both`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the parts are what is wanted"
)]
fn halves(both: usize) -> [u16; 2] {
    [both as u16, (both >> 16) as u16]
}

fn of_the_window<T>(what: impl FnOnce(&Window) -> T) -> Option<T> {
    WINDOW.with_borrow(|window| window.as_ref().map(what))
}

fn is_new_taskbar(message: u32) -> bool {
    of_the_window(|window| window.taskbar_created == message).unwrap_or(false)
}

fn wish(wish: Wish) {
    // Nobody may listen any more: the program ends.
    of_the_window(|window| window.wishes.send(wish).ok());
}

/// Puts the icon into the taskbar, which may not be there yet: its window is
/// told when it is.
fn add(window: HWND) {
    let Some(shared) = of_the_window(|window| Arc::clone(&window.shared)) else {
        return;
    };
    let seen = shared.lock().seen.clone();
    let picture = Picture::of(&seen);
    let mut data = saying(window, &seen, &picture);
    data.uFlags |= NIF_MESSAGE;
    data.uCallbackMessage = AT_THE_ICON;
    let has_a_place = notify(NIM_ADD, &data);
    if has_a_place {
        data.Anonymous = NOTIFYICONDATAW_0 {
            uVersion: NOTIFYICON_VERSION_4,
        };
        notify(NIM_SETVERSION, &data);
    } else {
        tracing::debug!("the taskbar took no icon");
    }
    shared.has_a_place.store(has_a_place, Ordering::Relaxed);
}

/// Says what is to be seen now, and announces it if it is news.
fn say(window: HWND) {
    let Some(shared) = of_the_window(|window| Arc::clone(&window.shared)) else {
        return;
    };
    if !shared.has_a_place.load(Ordering::Relaxed) {
        add(window);
    }
    let (seen, is_news) = {
        let mut said = shared.lock();
        (said.seen.clone(), std::mem::take(&mut said.is_news))
    };
    let picture = Picture::of(&seen);
    let mut data = saying(window, &seen, &picture);
    if is_news {
        data.uFlags |= NIF_INFO;
        data.szInfoTitle = shapes::fitted(NAME);
        data.szInfo = shapes::fitted(&seen.text);
        data.dwInfoFlags = NIIF_USER;
    }
    if !notify(NIM_MODIFY, &data) {
        shared.has_a_place.store(false, Ordering::Relaxed);
        // It is told once there is a taskbar again, or with the next change.
        shared.lock().is_news |= is_news;
    }
}

/// Which icon is meant: the one of `window`.
fn about(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>().try_into().unwrap_or_default(),
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

/// The icon as `picture`, with what is `seen` as its tip.
fn saying(window: HWND, seen: &Seen, picture: &Picture) -> NOTIFYICONDATAW {
    let mut data = about(window);
    data.uFlags = NIF_TIP | NIF_SHOWTIP;
    data.szTip = shapes::fitted(&format!("{NAME}\n{}", seen.text));
    if let Some(icon) = picture.0 {
        data.uFlags |= NIF_ICON;
        data.hIcon = icon;
    }
    data
}

#[allow(unsafe_code, reason = "a call into Windows")]
fn notify(what: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: the data says its own size and lives through the call, and so
    // does the picture in it, of which Windows makes a copy.
    unsafe { Shell_NotifyIconW(what, data) }.as_bool()
}

/// A picture that Windows knows, if it took it.
struct Picture(Option<HICON>);

impl Picture {
    #[allow(unsafe_code, reason = "calls into Windows")]
    fn of(seen: &Seen) -> Self {
        // SAFETY: it asks for a number.
        let wanted = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let size = u16::try_from(wanted).unwrap_or_default().clamp(16, 256);
        let Halves { mask, colours } = Halves::of(picture::drawn(size, seen.is_watched), size);
        let width = i32::from(size);
        // SAFETY: both halves are as long as their size says, one bit and 32
        // for each pixel, and Windows copies them.
        let icon =
            unsafe { CreateIcon(None, width, width, 1, 32, mask.as_ptr(), colours.as_ptr()) };
        if let Err(error) = &icon {
            tracing::warn!(%error, "the icon has no picture");
        }
        Self(icon.ok())
    }
}

impl Drop for Picture {
    #[allow(unsafe_code, reason = "a call into Windows")]
    fn drop(&mut self) {
        if let Some(icon) = self.0 {
            // SAFETY: it was created by `of`, and nothing else has it.
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

/// Shows the menu at a place of the screen, and sends what is chosen in it.
fn choose(window: HWND, x: i32, y: i32) {
    let texts = of_the_window(|window| {
        let text = window.shared.lock().seen.text.clone();
        [&text, &window.labels.open, &window.labels.stop]
            .map(|text| HSTRING::from(shapes::without_shortcuts(text)))
    });
    let Some(texts) = texts else {
        return;
    };
    match chosen(window, x, y, &texts) {
        Ok(OPEN) => wish(Wish::Open(None)),
        Ok(STOP) => wish(Wish::Stop),
        // Whoever used the keyboard is back at the icon.
        Ok(_) => {
            notify(NIM_SETFOCUS, &about(window));
        }
        Err(error) => tracing::warn!(%error, "the icon has no menu"),
    }
}

/// What was chosen in a menu of `texts`, or 0. It returns once the menu is
/// closed.
#[allow(unsafe_code, reason = "calls into Windows")]
fn chosen(
    window: HWND,
    x: i32,
    y: i32,
    [text, open, stop]: &[HSTRING; 3],
) -> windows::core::Result<usize> {
    // SAFETY: the menu is of this thread, and destroyed below.
    let menu = unsafe { CreatePopupMenu() }?;
    let filled = || {
        // SAFETY: the menu is there, and Windows copies each text.
        unsafe {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, text)?;
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu, MF_STRING, OPEN, open)?;
            AppendMenuW(menu, MF_STRING, STOP, stop)
        }
    };
    let chosen = filled().map(|()| {
        // SAFETY: the window is of this thread. A menu whose window is not in
        // front would not close when something else is pressed.
        let _ = unsafe { SetForegroundWindow(window) };
        // SAFETY: menu and window are there and of this thread. Nothing of
        // this program is borrowed while the window is told of other things.
        let chosen = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                x,
                y,
                None,
                window,
                None,
            )
        };
        // The second half of having the menu close as it should.
        tell(window, WM_NULL);
        usize::try_from(chosen.0).unwrap_or_default()
    });
    // SAFETY: it was created above and is shown no more.
    let _ = unsafe { DestroyMenu(menu) };
    chosen
}
