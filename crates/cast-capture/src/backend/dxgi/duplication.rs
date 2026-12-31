//! A display that Windows duplicates for this program.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use cast_frame::{Frame, PointerNews, Size};
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
    DXGI_MODE_ROTATION_ROTATE270, DXGI_RATIONAL,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    IDXGIOutputDuplication,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::Interface;

use super::cursor;
use super::dating::{self, Counter};
use super::failed::{CallFailed, failed};
use super::follow::{Failure, Screen, Shown};
use super::picture::Pictures;
use super::pointer::{self, Pointer};
use super::turn::Turn;
use crate::Region;

/// A duplicated display, and what is made of its pictures.
#[derive(Debug)]
pub(super) struct Source {
    pub(super) duplication: IDXGIOutputDuplication,
    /// The device it was duplicated for.
    pub(super) device: ID3D11Device,
    /// Whether its pictures stay on that device, for an encoder there.
    pub(super) on_card: bool,
    pub(super) region: Option<Region>,
    /// What the timestamps of its pictures count from.
    pub(super) epoch: Instant,
}

/// Takes the pictures of a duplicated display.
///
/// Windows lends one picture at a time, and it is given back just before
/// the next one is asked for, as Windows recommends: until then it only
/// notes what changes, and copies all of it at once.
#[derive(Debug)]
pub(super) struct Duplicated {
    source: Source,
    turn: Turn,
    /// How often the display refreshes a second, if Windows says.
    refreshes: Option<NonZeroU32>,
    /// Whether Windows is owed the picture it lent last.
    borrowed: bool,
    /// What copies the pictures, once the first one has shown their size.
    pictures: Option<Pictures>,
    pointer: Pointer,
}

impl Duplicated {
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    pub(super) fn new(source: Source) -> Self {
        // SAFETY: a call on a duplication that is alive.
        let description = unsafe { source.duplication.GetDesc() };
        Self {
            source,
            turn: turn_for(description.Rotation),
            refreshes: whole(description.ModeDesc.RefreshRate),
            borrowed: false,
            pictures: None,
            pointer: Pointer::new(),
        }
    }

    /// Gives back the picture that was lent last, if one was.
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    fn give_back(&mut self) -> Result<(), CallFailed> {
        if !std::mem::take(&mut self.borrowed) {
            return Ok(());
        }
        // SAFETY: a call on a duplication that is alive, whose picture
        // nothing holds any more.
        unsafe { self.source.duplication.ReleaseFrame() }
            .map_err(failed("IDXGIOutputDuplication::ReleaseFrame"))
    }

    /// Borrows the next picture, if one comes within `timeout` or the
    /// pointer changes, with what Windows says about both.
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    fn borrow(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<(ID3D11Texture2D, DXGI_OUTDUPL_FRAME_INFO)>, CallFailed> {
        const CALL: &str = "IDXGIOutputDuplication::AcquireNextFrame";
        // Rounded up: a wait of less than a millisecond is not none.
        let millis = timeout.as_nanos().div_ceil(1_000_000);
        // One below the largest, which would mean without end.
        let millis = u32::try_from(millis).unwrap_or(u32::MAX - 1);
        let mut about = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut picture = None;
        // SAFETY: a call on a duplication that is alive and holds no
        // picture, which was given back before. What it says is written
        // where it is asked for.
        let lent = unsafe {
            self.source
                .duplication
                .AcquireNextFrame(millis, &raw mut about, &raw mut picture)
        };
        match lent {
            Ok(()) => {}
            Err(none) if none.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(failure) => return Err(failed(CALL)(failure)),
        }
        // A wait that was abandoned, as when the desktop is gone, counts as
        // a success and lends nothing.
        let picture = picture.ok_or_else(|| failed(CALL)(DXGI_ERROR_ACCESS_LOST.into()))?;
        self.borrowed = true;
        let picture = picture
            .cast()
            .map_err(failed("IDXGIResource::QueryInterface(ID3D11Texture2D)"))?;
        Ok(Some((picture, about)))
    }

    /// What is new of the pointer, by what Windows says `about` a picture
    /// lent in `size`.
    fn news_of_the_pointer(
        &mut self,
        about: &DXGI_OUTDUPL_FRAME_INFO,
        size: Size,
    ) -> Vec<PointerNews> {
        let update = cursor::update(&self.source.duplication, about);
        let region = self.source.region;
        self.pointer.follow(update, self.turn.upright(size), || {
            pointer::within(region?, cursor::points_at()?)
        })
    }

    /// A frame of `picture`, lent in `size`, if it is a new one. Windows
    /// says that the screen showed it at `presented`, by the performance
    /// counter.
    fn frame_of(
        &mut self,
        picture: &ID3D11Texture2D,
        size: Size,
        presented: i64,
    ) -> Result<Option<Frame>, Failure> {
        let counter = counter()?;
        let now = self.source.epoch.elapsed();
        let first = self.pictures.is_none();
        let Some(pts) = dating::timestamp(presented, first, now, counter) else {
            return Ok(None);
        };

        let pictures = match &mut self.pictures {
            Some(pictures) if pictures.size() == size => pictures,
            changed => {
                let Source {
                    device, on_card, ..
                } = &self.source;
                changed.insert(Pictures::new(device, size, self.turn, *on_card))
            }
        };
        pictures.copy(picture, pts).map(Some)
    }
}

impl Screen for Duplicated {
    fn next(&mut self, timeout: Duration) -> Result<Shown, Failure> {
        self.give_back()?;
        let Some((picture, about)) = self.borrow(timeout)? else {
            return Ok(Shown::default());
        };
        let size = size_of(&picture);
        let pointer = self.news_of_the_pointer(&about, size);
        let frame = self.frame_of(&picture, size, about.LastPresentTime)?;
        Ok(Shown {
            frame,
            pictures: about.AccumulatedFrames,
            pointer,
        })
    }

    fn region(&self) -> Option<Region> {
        self.source.region
    }

    fn refresh_rate(&self) -> Option<NonZeroU32> {
        self.refreshes
    }
}

/// `rate` as a whole number of times a second, the nearest. None for what is
/// no rate, as Windows gives for a display that has none.
fn whole(rate: DXGI_RATIONAL) -> Option<NonZeroU32> {
    let half = rate.Denominator / 2;
    let whole = rate
        .Numerator
        .saturating_add(half)
        .checked_div(rate.Denominator)?;
    NonZeroU32::new(whole)
}

/// How far the pictures of a display that Windows says is turned by
/// `rotation` have to be turned to stand upright.
const fn turn_for(rotation: DXGI_MODE_ROTATION) -> Turn {
    match rotation {
        DXGI_MODE_ROTATION_ROTATE90 => Turn::Quarter,
        DXGI_MODE_ROTATION_ROTATE180 => Turn::Half,
        DXGI_MODE_ROTATION_ROTATE270 => Turn::ThreeQuarters,
        _ => Turn::None,
    }
}

/// The size of `texture`, in pixels.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn size_of(texture: &ID3D11Texture2D) -> Size {
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the description is written where it is asked for.
    unsafe { texture.GetDesc(&raw mut description) };
    Size::new(description.Width, description.Height)
}

/// What the performance counter reads.
#[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
fn counter() -> Result<Counter, CallFailed> {
    let (mut now, mut per_second) = (0, 0);
    // SAFETY: each number is written where it is asked for.
    unsafe { QueryPerformanceCounter(&raw mut now) }.map_err(failed("QueryPerformanceCounter"))?;
    // SAFETY: as above.
    unsafe { QueryPerformanceFrequency(&raw mut per_second) }
        .map_err(failed("QueryPerformanceFrequency"))?;
    Ok(Counter { now, per_second })
}
