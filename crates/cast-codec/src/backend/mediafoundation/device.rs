//! The graphics card with an encoder: the first there is, in the order
//! Windows names its cards, which begins with the one of the main display.

#![allow(
    unsafe_code,
    reason = "Direct3D and DXGI are reached only through unsafe calls"
)]

use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, Frame, FrameError, GpuDevice, PixelFormat, Size};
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
    IMFActivate, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_FRIENDLY_NAME_Attribute, MFT_TRANSFORM_CLSID_Attribute,
};
use windows::core::{GUID, Interface};

use super::call::{CallError, called, chain};
use super::library::{Library, LoadError};
use super::prompt::run_at_full_speed;
use super::rate::{Rate, follows_changes};
use super::session::{Session, SessionError};
use super::settings::Settings;
use super::stream::Finished;
use super::transform::{Mft, MftError, Setup, format_of};
use crate::Target;

/// The encoders of a card, the ones its driver would rather have used first.
const IN_HARDWARE: MFT_ENUM_FLAG =
    MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);

/// The picture that tells whether an encoder encodes at all.
const TRIAL_SIZE: Size = Size::new(1280, 720);

/// The stream a trial is of.
const TRIAL_TARGET: Target = Target {
    bitrate: NonZeroU32::new(10_000_000).unwrap(),
    frame_rate: NonZeroU32::new(60).unwrap(),
};

/// The codecs that encoders are looked for of.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// A graphics card with encoders that were seen to encode.
#[derive(Debug, Clone)]
pub(crate) struct Device {
    /// The card, protected for several threads.
    gpu: GpuDevice,
    /// What Windows calls the card.
    adapter: LUID,
    /// One of each codec that it encodes: one at the least.
    encoders: Vec<Found>,
}

/// An encoder that was found on a card.
#[derive(Debug, Clone)]
struct Found {
    codec: Codec,
    /// What Windows calls it.
    identifier: GUID,
    /// What its vendor calls it.
    name: String,
}

impl Device {
    /// Finds the first card with an encoder that makes a frame of one
    /// picture, and at once, and which codecs it does that in.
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

    /// The encoders of `card` that encode, if there is one.
    fn on(library: &'static Library, card: &IDXGIAdapter1) -> Result<Option<Self>, CallError> {
        // SAFETY: a call on an object that is alive.
        let description = called("IDXGIAdapter1::GetDesc1", unsafe { card.GetDesc1() })?;
        if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() != 0 {
            return Ok(None);
        }
        let adapter = description.AdapterLuid;
        let mut brought = Vec::new();
        for codec in CODECS {
            for encoder in library.encoders(format_of(codec), IN_HARDWARE, Some(adapter))? {
                // SAFETY: a call on an object that is alive.
                let identifier = called("GetGUID(MFT_TRANSFORM_CLSID_Attribute)", unsafe {
                    encoder.GetGUID(&MFT_TRANSFORM_CLSID_Attribute)
                })?;
                brought.push(Found {
                    codec,
                    identifier,
                    name: name_of(&encoder),
                });
            }
        }
        if brought.is_empty() {
            return Ok(None);
        }
        let mut device = Self {
            gpu: device_of(card)?,
            adapter,
            encoders: Vec::new(),
        };
        for encoder in brought {
            if device.name(encoder.codec).is_none() && device.encodes_with(&encoder) {
                device.encoders.push(encoder);
            }
        }
        Ok((!device.encoders.is_empty()).then_some(device))
    }

    /// Whether `encoder` makes a frame of a picture, and can be told another
    /// rate while it does, which is logged.
    fn encodes_with(&self, encoder: &Found) -> bool {
        let Found { codec, name, .. } = encoder;
        match self.try_out(encoder) {
            Ok((refused, _)) if !follows_changes(*codec, &refused) => {
                tracing::info!(
                    ?codec,
                    encoder = name,
                    ?refused,
                    "an encoder keeps to one rate alone, and is left"
                );
                false
            }
            Ok((refused, made)) => {
                tracing::info!(
                    ?codec,
                    encoder = name,
                    ?refused,
                    quantizer = made.quantizer,
                    "a graphics card encodes through Media Foundation"
                );
                true
            }
            Err(failure) => {
                let failure = chain(&failure);
                tracing::info!(
                    ?codec,
                    encoder = name,
                    failure,
                    "an encoder does not encode"
                );
                false
            }
        }
    }

    /// What the vendor of the card calls its encoder of `codec`, if it has
    /// one.
    pub(crate) fn name(&self, codec: Codec) -> Option<&str> {
        self.encoder_of(codec).map(|found| found.name.as_str())
    }

    fn encoder_of(&self, codec: Codec) -> Option<&Found> {
        self.encoders.iter().find(|found| found.codec == codec)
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

    /// Starts a stream of `setup` on the encoder of its codec.
    pub(super) fn session(&self, setup: &Setup) -> Result<Session<Mft>, DeviceError> {
        let encoder = self.encoder_of(setup.codec).ok_or(DeviceError::NoEncoder)?;
        self.start(encoder, setup).map(|(session, _)| session)
    }

    /// What the encoder does not do of what a stream of `setup` asks.
    #[cfg(test)]
    pub(super) fn refused_of(&self, setup: &Setup) -> Result<Vec<&'static str>, DeviceError> {
        let encoder = self.encoder_of(setup.codec).ok_or(DeviceError::NoEncoder)?;
        self.start(encoder, setup).map(|(_, refused)| refused)
    }

    /// Starts a stream on `encoder`, and says what it does not do of what it
    /// is asked for.
    fn start(
        &self,
        encoder: &Found,
        setup: &Setup,
    ) -> Result<(Session<Mft>, Vec<&'static str>), DeviceError> {
        let library = Library::get()?;
        // Looked for anew each time: an encoder that was let go of cannot
        // be had again from what made it.
        let encoders = library.encoders(format_of(setup.codec), IN_HARDWARE, Some(self.adapter))?;
        let is_ours = |other: &IMFActivate| {
            // SAFETY: a call on an object that is alive.
            let identifier = unsafe { other.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) };
            identifier.is_ok_and(|identifier| identifier == encoder.identifier)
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
        let session = Session::new(setup.codec, encoder, events, &header, keeps_references)?;
        Ok((session, refused))
    }

    /// Encodes one black picture. An encoder that keeps it to itself until
    /// it is given more is of no use here, and is found out by it.
    fn try_out(&self, encoder: &Found) -> Result<(Vec<&'static str>, Finished), DeviceError> {
        let setup = Setup {
            codec: encoder.codec,
            size: TRIAL_SIZE,
            frame_rate: TRIAL_TARGET.frame_rate,
            rate: Rate::of(TRIAL_TARGET, TRIAL_TARGET.frame_rate),
            settings: Settings::of(encoder.codec),
            long_term: false,
        };
        let (mut session, refused) = self.start(encoder, &setup)?;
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
    #[error("no graphics card has an encoder that can be used")]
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
