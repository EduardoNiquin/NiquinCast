//! The screen of a Windows desktop, through the duplication of its display
//! that DXGI offers.
//!
//! It shows one display: the main one, unless another was chosen and is there
//! (ADR 0079). No user is asked, and nothing on the screen says that it is
//! captured. The pointer comes beside the picture where the graphics card
//! draws it over the desktop, as it does unless a program gives it a shape
//! or an effect that the card does not draw: it is part of the picture then
//! (ADR 0062).
//!
//! Windows hands out a picture when the screen changes, not at a fixed
//! rate: a screen that stands still gives nothing but news of the pointer,
//! and capturing it times out. So does a display whose picture Windows keeps to itself, as while
//! the desktop is locked: it is asked for again until it is back.
//!
//! # Threads
//!
//! A picture is asked for, and copied, on the thread that asks for a frame.
//! While that one is busy, as with encoding the frame before, a second one
//! takes the pictures that come and keeps the newest (ADR 0081). Direct3D
//! keeps the device to the call that waits for a picture: while it waits, no
//! other thread gets anything done on the device that an encoder shares. So
//! only the first waits there, which encodes nothing meanwhile.
//!
//! # Units
//!
//! The part of the desktop shown is in pixels of the display, whatever its
//! scale, counted from the top left corner of the main display. They
//! are what `SendInput` counts in when its places are shares of the whole
//! desktop, as long as the size of the desktop is asked for in pixels too:
//! a program that has not told Windows that it knows of scaled displays is
//! told a smaller one.

// What needs nothing of Windows is built for the tests of any system. The
// rest is Windows' alone.
mod ahead;
mod choice;
mod dating;
mod follow;
mod naming;
mod pace;
mod pointer;
mod shape;
mod turn;

#[cfg(target_os = "windows")]
mod capturer;
#[cfg(target_os = "windows")]
mod card;
#[cfg(target_os = "windows")]
mod cursor;
#[cfg(target_os = "windows")]
mod desktop;
#[cfg(target_os = "windows")]
mod displays;
#[cfg(target_os = "windows")]
mod duplication;
#[cfg(target_os = "windows")]
mod failed;
#[cfg(target_os = "windows")]
mod memory;
#[cfg(target_os = "windows")]
mod picture;
#[cfg(all(test, target_os = "windows"))]
mod testing;

#[cfg(target_os = "windows")]
pub(super) use self::capturer::DxgiCapturer;

/// The displays that are part of the desktop, from left to right.
#[cfg(target_os = "windows")]
pub(super) fn displays() -> Vec<cast_core::displays::Display> {
    let displays = displays::attached();
    displays.into_iter().map(|(_, display)| display).collect()
}
