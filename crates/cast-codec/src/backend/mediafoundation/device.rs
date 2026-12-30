//! The graphics card with an encoder: the first there is, in the order
//! Windows names its cards, which begins with the one of the main display.

#![allow(
    unsafe_code,
    reason = "Direct3D and DXGI are reached only through unsafe calls"
)]

use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Frame, FrameError, GpuDevice, PixelFormat, Size};
use windows::Win32::Foundation::{E_POINTER, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute,
    MFT_TRANSFORM_CLSID_Attribute,
};
use windows::core::{GUID, Interface};

use super::call::{CallError, called, chain};
use super::h264::Finished;
use super::library::{Library, LoadError};
use super::prompt::run_at_full_speed;
use super::rate::Rate;
use super::session::{Session, SessionError};
use super::transform::{Mft, MftError, Setup};
use crate::Target;

/// The picture that tells whether an encoder encodes at all.
const TRIAL_SIZE: Size = Size::new(1280, 720);

/// The stream a trial is of.
const TRIAL_TARGET: Target = Target {
    bitrate: NonZeroU32::new(10_000_000).unwrap(),
    frame_rate: NonZeroU32::new(60).unwrap(),
};

/// A graphics card with an encoder of H.264 that was seen to encode.
#[derive(Debug, Clone)]
pub(crate) struct Device {
    /// The card, protected for several threads.
    gpu: GpuDevice,
    /// What Windows calls the card.
    adapter: LUID,
    /// What Windows calls the encoder.
    encoder: GUID,
    /// What its vendor calls it.
    name: String,
}

impl Device {
    /// Finds the first card with an encoder that makes a frame of one
    /// picture, and at once.
    pub(crate) fn open() -> Result<Self, DeviceError> {
        let library = Library::get()?;
        // SAFETY: a call without conditions.
        let factory: IDXGIFactory1 = called("CreateDXGIFactory1", unsafe { CreateDXGIFactory1() })?;
        // SAFETY: a call on an object that is alive. It fails past the last
        // card.
        let cards = (0..).map_while(|place| unsafe { factory.EnumAdapters1(place) }.ok());
        for card in cards {
            // One card that cannot be used does not stand in the way of the
            // next.
            match Self::on(library, &card) {
                Ok(Some(device)) => {
                    run_at_full_speed();
                    return Ok(device);
                }
                Ok(None) => {}
                Err(failure) => tracing::info!(%failure, "a graphics card cannot be used"),
            }
        }
        Err(DeviceError::NoEncoder)
    }

    /// The first encoder of `card` that encodes.
    fn on(library: &'static Library, card: &IDXGIAdapter1) -> Result<Option<Self>, CallError> {
        // SAFETY: a call on an object that is alive.
        let description = called("IDXGIAdapter1::GetDesc1", unsafe { card.GetDesc1() })?;
        if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() != 0 {
            return Ok(None);
        }
        let adapter = description.AdapterLuid;
        let encoders = library.encoders(
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(adapter),
        )?;
        if encoders.is_empty() {
            return Ok(None);
        }
        let gpu = device_of(card)?;
        for encoder in &encoders {
            // SAFETY: a call on an object that is alive.
            let identifier = called("GetGUID(MFT_TRANSFORM_CLSID_Attribute)", unsafe {
                encoder.GetGUID(&MFT_TRANSFORM_CLSID_Attribute)
            })?;
            let device = Self {
                gpu: gpu.clone(),
                adapter,
                encoder: identifier,
                name: name_of(encoder),
            };
            match device.try_out() {
                Ok((refused, made)) => {
                    tracing::info!(
                        encoder = device.name,
                        ?refused,
                        quantizer = made.quantizer,
                        "a graphics card encodes H.264 through Media Foundation"
                    );
                    return Ok(Some(device));
                }
                Err(failure) => {
                    let failure = chain(&failure);
                    tracing::info!(encoder = device.name, failure, "an encoder does not encode");
                }
            }
        }
        Ok(None)
    }

    /// What the vendor of the card calls the encoder.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The card, for whoever puts pictures on it.
    pub(crate) fn gpu_device(&self) -> GpuDevice {
        self.gpu.clone()
    }

    /// Whether the card is gone, as when its driver has started anew: nothing
    /// works on this device any more, and another has to be opened.
    pub(crate) fn is_lost(&self) -> bool {
        // SAFETY: a call on an object that is alive.
        unsafe { self.gpu.device().GetDeviceRemovedReason() }.is_err()
    }

    /// Starts a stream of `setup` on the encoder.
    pub(super) fn session(&self, setup: &Setup) -> Result<Session<Mft>, DeviceError> {
        self.start(setup).map(|(session, _)| session)
    }

    /// What the encoder does not do of what a stream of `setup` asks.
    #[cfg(test)]
    pub(super) fn refused_of(&self, setup: &Setup) -> Result<Vec<&'static str>, DeviceError> {
        self.start(setup).map(|(_, refused)| refused)
    }

    /// Starts a stream, and says what the encoder does not do of what it
    /// is asked for.
    fn start(&self, setup: &Setup) -> Result<(Session<Mft>, Vec<&'static str>), DeviceError> {
        let library = Library::get()?;
        // Looked for anew each time: an encoder that was let go of cannot
        // be had again from what made it.
        let encoders = library.encoders(
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(self.adapter),
        )?;
        let is_ours = |encoder: &IMFActivate| {
            // SAFETY: a call on an object that is alive.
            let identifier = unsafe { encoder.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) };
            identifier.is_ok_and(|identifier| identifier == self.encoder)
        };
        let encoder = encoders
            .into_iter()
            .find(is_ours)
            .ok_or(DeviceError::NoEncoder)?;
        let encoder = Mft::open(library, encoder, Some(self.gpu.clone()), setup)?;
        let refused = encoder.refused().to_vec();
        let keeps_references = encoder.keeps_references(setup);
        let header = encoder.header();
        let events = encoder.start()?;
        let session = Session::new(encoder, events, &header, keeps_references)?;
        Ok((session, refused))
    }

    /// Encodes one black picture. An encoder that keeps it to itself until
    /// it is given more is of no use here, and is found out by it.
    fn try_out(&self) -> Result<(Vec<&'static str>, Finished), DeviceError> {
        let setup = Setup {
            size: TRIAL_SIZE,
            frame_rate: TRIAL_TARGET.frame_rate,
            rate: Rate::of(TRIAL_TARGET, TRIAL_TARGET.frame_rate),
            long_term: false,
        };
        let (mut session, refused) = self.start(&setup)?;
        let pixels = vec![0; Frame::packed_len(TRIAL_SIZE, PixelFormat::Bgrx8)?];
        let black = Frame::from_packed(TRIAL_SIZE, PixelFormat::Bgrx8, pixels, Duration::ZERO)?;
        let made = session.encode(&black, true)?;
        Ok((refused, made))
    }
}

/// A device of Direct3D 11 on `card`, for encoding, for capturing a screen
/// to it, and for several threads.
fn device_of(card: &IDXGIAdapter1) -> Result<GpuDevice, CallError> {
    let mut device = None;
    // SAFETY: asks for a device on a card that is alive, which is what the
    // unknown type of driver goes with; the device is written where it is
    // asked for.
    called("D3D11CreateDevice", unsafe {
        D3D11CreateDevice(
            card,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )
    })?;
    let missing = || E_POINTER.into();
    let device: ID3D11Device = called("D3D11CreateDevice", device.ok_or_else(missing))?;
    // SAFETY: calls on objects that are alive. The last says whether the
    // context was protected before.
    unsafe {
        let context = called(
            "ID3D11Device::GetImmediateContext",
            device.GetImmediateContext(),
        )?;
        let protection: ID3D11Multithread =
            called("QueryInterface(ID3D11Multithread)", context.cast())?;
        let _was_protected = protection.SetMultithreadProtected(true);
    }
    Ok(GpuDevice::new(device))
}

/// What the vendor calls `encoder`.
fn name_of(encoder: &IMFActivate) -> String {
    let key = &MFT_FRIENDLY_NAME_Attribute;
    // SAFETY: a call on an object that is alive.
    let len = unsafe { encoder.GetStringLength(key) }.unwrap_or(0);
    // With room for the zero that ends it.
    let mut name = vec![0; usize::try_from(len).unwrap_or(0) + 1];
    // SAFETY: as above, with as much memory as was asked for.
    if unsafe { encoder.GetString(key, &mut name, None) }.is_err() {
        return "an encoder without a name".to_owned();
    }
    name.pop();
    String::from_utf16_lossy(&name)
}

/// Why no stream could be started on a card.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DeviceError {
    /// This Windows has no Media Foundation.
    #[error(transparent)]
    Load(#[from] LoadError),
    /// No card has an encoder that encodes, or the one that had it is gone.
    #[error("no graphics card has an encoder of H.264 that can be used")]
    NoEncoder,
    /// A call failed.
    #[error(transparent)]
    Call(#[from] CallError),
    /// The encoder could not be set up.
    #[error("the encoder could not be set up")]
    Setup(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The encoder did not encode the picture it was tried with.
    #[error("the encoder made no frame of its first picture")]
    Trial(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The picture to try it with could not be made.
    #[error("the picture to try an encoder with could not be made")]
    Picture(#[from] FrameError),
}

impl From<MftError> for DeviceError {
    fn from(failure: MftError) -> Self {
        Self::Setup(Box::new(failure))
    }
}

impl From<SessionError<MftError>> for DeviceError {
    fn from(failure: SessionError<MftError>) -> Self {
        Self::Trial(Box::new(failure))
    }
}
