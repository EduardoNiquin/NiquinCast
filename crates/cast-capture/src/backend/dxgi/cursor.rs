//! Asks Windows about its pointer.

use cast_frame::Size;
use windows::Win32::Graphics::Dxgi::{
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIOutputDuplication,
};
use windows::Win32::UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo};

use super::failed::{CallFailed, failed};
use super::pointer::Update;
use super::shape::{Drawing, Kind};

/// What changed of the pointer, by what Windows says `about` the picture
/// that `duplication` has lent last.
pub(super) fn update(
    duplication: &IDXGIOutputDuplication,
    about: &DXGI_OUTDUPL_FRAME_INFO,
) -> Option<Update> {
    // Without a date, what is said of it means nothing.
    if about.LastMouseUpdateTime == 0 {
        return None;
    }
    let position = about.PointerPosition;
    let corner = (position.Position.x, position.Position.y);
    Some(Update {
        corner: position.Visible.as_bool().then_some(corner),
        drawing: drawing(duplication, about.PointerShapeBufferSize),
    })
}

/// How the pointer is drawn from now on, in `length` bytes: none of them say
/// that it is drawn as before, and so does this of what it cannot read.
///
/// That is no reason to go without the picture. If the display is gone, the
/// next call says so too.
fn drawing(duplication: &IDXGIOutputDuplication, length: u32) -> Option<Drawing> {
    if length == 0 {
        return None;
    }
    let (about, bytes) = shape(duplication, length)
        .inspect_err(|failure| tracing::warn!(%failure, "the pointer keeps the look it had"))
        .ok()?;
    let kind = match DXGI_OUTDUPL_POINTER_SHAPE_TYPE(about.Type.cast_signed()) {
        DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME => Kind::Monochrome,
        DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR => Kind::Colour,
        DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR => Kind::MaskedColour,
        other => {
            tracing::warn!(kind = other.0, "the pointer is drawn in an unknown way");
            return None;
        }
    };
    Some(Drawing {
        kind,
        size: Size::new(about.Width, about.Height),
        pitch: about.Pitch,
        hotspot: (about.HotSpot.x, about.HotSpot.y),
        bytes,
    })
}

/// The `length` bytes the new pointer is drawn with, and what Windows says
/// about them.
#[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
fn shape(
    duplication: &IDXGIOutputDuplication,
    length: u32,
) -> Result<(DXGI_OUTDUPL_POINTER_SHAPE_INFO, Vec<u8>), CallFailed> {
    let mut bytes = vec![0; usize::try_from(length).expect("a u32 fits in the memory of Windows")];
    let mut needed = 0;
    let mut about = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    // SAFETY: a call on a duplication that is alive. There are `length`
    // bytes to write to, and what else it says is written where it is asked
    // for.
    unsafe {
        duplication.GetFramePointerShape(
            length,
            bytes.as_mut_ptr().cast(),
            &raw mut needed,
            &raw mut about,
        )
    }
    .map_err(failed("IDXGIOutputDuplication::GetFramePointerShape"))?;
    Ok((about, bytes))
}

/// The place on the desktop that the pointer points at, if Windows shows
/// one, whoever draws it.
#[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
pub(super) fn points_at() -> Option<(i32, i32)> {
    let mut about = CURSORINFO {
        cbSize: u32::try_from(size_of::<CURSORINFO>()).ok()?,
        ..CURSORINFO::default()
    };
    // SAFETY: what is written says how large it is, and is written where it
    // is asked for.
    unsafe { GetCursorInfo(&raw mut about) }
        .inspect_err(|error| tracing::debug!(%error, "Windows does not say where its pointer is"))
        .ok()?;
    // A program hides it by a count, or by giving it no looks at all.
    let is_shown = about.flags == CURSOR_SHOWING && !about.hCursor.is_invalid();
    is_shown.then_some((about.ptScreenPos.x, about.ptScreenPos.y))
}
