//! The displays of a Windows desktop, as its settings have them.

use cast_core::displays::Display;
use cast_frame::Size;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE,
    DISPLAY_DEVICE_STATE_FLAGS, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS,
    ENUM_DISPLAY_SETTINGS_FLAGS, EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;
use windows::core::PCWSTR;

use super::choice;
use crate::Region;

/// What Windows calls a display until its settings change, ended by a zero.
/// Another display may have the name later.
pub(super) type Name = [u16; 32];

/// The displays that are part of the desktop, from left to right, each with
/// its name.
pub(super) fn attached() -> Vec<(Name, Display)> {
    let devices = (0..).map_while(|index| device(PCWSTR::null(), index, 0));
    let mut displays: Vec<_> = devices
        .filter(|device| is(device, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP))
        .filter_map(|device| Some((device.DeviceName, described(&device)?)))
        .collect();
    displays.sort_by_key(|(_, display)| (display.x, display.y));
    displays
}

/// The part of the desktop that the display called `name` shows, in pixels
/// of the display.
///
/// Asked of the settings of the display and not of DXGI: what that says
/// depends on whether the program told Windows that it knows of scaled
/// displays, and this does not.
#[allow(unsafe_code, reason = "GDI is reached through unsafe calls")]
pub(super) fn region_of(name: &Name) -> Option<Region> {
    let mut settings = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>()).ok()?,
        ..DEVMODEW::default()
    };
    // SAFETY: the name ends with a zero, as Windows wrote it, and lives
    // through the call. The settings say how large they are, and are
    // written where they are asked for.
    let told = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(name.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &raw mut settings,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    };
    if !told.as_bool() {
        return None;
    }
    // SAFETY: of a display, Windows writes this side of the union.
    let corner = unsafe { settings.Anonymous1.Anonymous2 }.dmPosition;
    Some(Region {
        x: corner.x,
        y: corner.y,
        size: Size::new(settings.dmPelsWidth, settings.dmPelsHeight),
    })
}

fn described(device: &DISPLAY_DEVICEW) -> Option<Display> {
    let Region { x, y, size } = region_of(&device.DeviceName)?;
    let name = PCWSTR(device.DeviceName.as_ptr());
    let monitor = self::device(name, 0, EDD_GET_DEVICE_INTERFACE_NAME);
    let monitor = monitor.and_then(|monitor| choice::id_in(&text(&monitor.DeviceID)));
    Some(Display {
        // One without a monitor, as that of a remote session, has nothing
        // that lasts.
        id: monitor.unwrap_or_else(|| text(&device.DeviceName)),
        is_main: is(device, DISPLAY_DEVICE_PRIMARY_DEVICE),
        x,
        y,
        width: size.width,
        height: size.height,
    })
}

/// The device numbered `index` of those that belong to `of`: the displays of
/// the machine if that is none, and the monitors of a display otherwise.
#[allow(unsafe_code, reason = "GDI is reached through unsafe calls")]
fn device(of: PCWSTR, index: u32, flags: u32) -> Option<DISPLAY_DEVICEW> {
    let mut device = DISPLAY_DEVICEW {
        cb: u32::try_from(size_of::<DISPLAY_DEVICEW>()).ok()?,
        ..DISPLAY_DEVICEW::default()
    };
    // SAFETY: `of` is none, or a name that Windows wrote with a zero at its
    // end and that its caller keeps through the call. The device says how
    // large it is, and is written where it is asked for.
    let is_there = unsafe { EnumDisplayDevicesW(of, index, &raw mut device, flags) };
    is_there.as_bool().then_some(device)
}

fn is(device: &DISPLAY_DEVICEW, what: DISPLAY_DEVICE_STATE_FLAGS) -> bool {
    device.StateFlags.contains(what)
}

/// What is written in `wide` before the zero that ends it.
fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&unit| unit == 0);
    String::from_utf16_lossy(&wide[..end.unwrap_or(wide.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_has_one_main_display_from_whose_corner_the_others_are_measured() {
        let displays = attached();

        // A machine of CI may have none.
        for (name, display) in &displays {
            assert!(!display.id.is_empty() && name.contains(&0));
            assert_eq!(display.is_main, (display.x, display.y) == (0, 0));
        }
        let main = displays.iter().filter(|(_, display)| display.is_main);
        assert_eq!(main.count(), usize::from(!displays.is_empty()));
    }
}
