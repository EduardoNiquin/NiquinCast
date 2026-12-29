//! The window of the icon, which there is with a taskbar and without.

use super::*;

#[test]
fn an_icon_that_is_pressed_is_a_wish_and_goes_when_it_is_dropped() {
    let seen = Seen {
        text: "Nobody is here".to_owned(),
        is_watched: false,
    };
    let labels = Labels {
        open: "Open".to_owned(),
        stop: "Stop".to_owned(),
    };
    let (sender, wishes) = mpsc::channel();
    let mut icon = AreaIcon::shown(&seen, labels, sender).unwrap();
    icon.show(&Seen {
        is_watched: true,
        ..seen
    });

    // What Windows says when somebody presses the icon.
    press(HWND(icon.window as *mut _));

    let patience = Duration::from_secs(10);
    assert_eq!(wishes.recv_timeout(patience), Ok(Wish::Open(None)));
    drop(icon);
    // The thread that had the other end is gone.
    let after = wishes.recv_timeout(patience);
    assert_eq!(after, Err(mpsc::RecvTimeoutError::Disconnected));
}

#[allow(unsafe_code, reason = "a call into Windows")]
fn press(window: HWND) {
    let event = LPARAM(isize::try_from(NIN_SELECT).unwrap());
    // SAFETY: nothing is pointed to, and the window is there.
    unsafe { PostMessageW(Some(window), AT_THE_ICON, WPARAM(0), event) }.unwrap();
}
