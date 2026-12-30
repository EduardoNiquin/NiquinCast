//! Finds the primary display of a Windows desktop, and asks to duplicate
//! it.

use std::time::Instant;

use cast_frame::{GpuDevice, Size};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, EnumDisplaySettingsExW,
};
use windows::core::{Interface, PCWSTR};

use super::duplication::{Duplicated, Source};
use super::failed::{CallFailed, failed};
use super::follow::{Desktop, Failure};
use crate::Region;

/// The primary display, whichever it is each time it is asked for.
#[derive(Debug)]
pub(super) struct PrimaryDisplay {
    /// The card of the encoder, until pictures are kept to memory.
    encoders: Option<GpuDevice>,
    /// A device made here, for a display that is on another card or when
    /// there is no encoder's.
    own: Option<ID3D11Device>,
    epoch: Instant,
}

impl PrimaryDisplay {
    /// The primary display, its pictures on `encoders` where it is on that
    /// card. Their timestamps count from `epoch`.
    pub(super) const fn new(encoders: Option<GpuDevice>, epoch: Instant) -> Self {
        Self {
            encoders,
            own: None,
            epoch,
        }
    }

    /// The primary display and a device on the card it is on.
    fn find(&mut self) -> Result<Found, Failure> {
        if let Some(device) = self.encoders.as_ref().map(GpuDevice::device)
            && let Some(output) = primary_of(&adapter_of(device)?)
        {
            return Ok(Found {
                output,
                device: device.clone(),
                on_card: true,
            });
        }
        if let Some(device) = &self.own
            && let Some(output) = primary_of(&adapter_of(device)?)
        {
            return Ok(Found {
                output,
                device: device.clone(),
                on_card: false,
            });
        }
        let (adapter, output) = search()?.ok_or_else(|| Failure::Away(NoDisplay.into()))?;
        let device = device_on(&adapter)?;
        self.own = Some(device.clone());
        Ok(Found {
            output,
            device,
            on_card: false,
        })
    }
}

impl Desktop for PrimaryDisplay {
    type Screen = Duplicated;

    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    fn open(&mut self) -> Result<Duplicated, Failure> {
        // Windows need not say so by itself: on a card that is gone it may
        // only find no display, for as long as it is asked.
        let encoders = self.encoders.as_ref().map(GpuDevice::device);
        for device in encoders.into_iter().chain(&self.own) {
            // SAFETY: a call on a device that is alive.
            unsafe { device.GetDeviceRemovedReason() }
                .map_err(failed("ID3D11Device::GetDeviceRemovedReason"))
                .map_err(|failure| Failure::CardLost(failure.into()))?;
        }
        let Found {
            output,
            device,
            on_card,
        } = self.find()?;
        // SAFETY: a call on an output that is alive, with a device on the
        // adapter the output is of.
        let duplication = unsafe { output.DuplicateOutput(&device) }
            .map_err(failed("IDXGIOutput1::DuplicateOutput"))?;
        if self.encoders.is_some() && !on_card {
            tracing::warn!(
                "the display is on another graphics card than the encoder: it is captured in memory"
            );
        }
        Ok(Duplicated::new(Source {
            duplication,
            device,
            on_card,
            region: region_of(&output),
            epoch: self.epoch,
        }))
    }

    fn keep_to_memory(&mut self) -> bool {
        self.encoders.take().is_some()
    }
}

/// A display that was found.
struct Found {
    output: IDXGIOutput1,
    device: ID3D11Device,
    /// Whether the device is the encoder's.
    on_card: bool,
}

/// No display is part of the desktop, as when the only one is unplugged.
#[derive(Debug, thiserror::Error)]
#[error("the desktop has no primary display")]
struct NoDisplay;

/// Looks through every graphics card for the primary display.
#[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
fn search() -> Result<Option<(IDXGIAdapter, IDXGIOutput1)>, CallFailed> {
    // SAFETY: makes an object of its own, for which nothing has to be ready.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(failed("CreateDXGIFactory1"))?;
    // SAFETY: a call on a factory that is alive. It fails past the last one.
    let adapters = (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok());
    for adapter in adapters {
        let adapter = adapter
            .cast()
            .map_err(failed("IDXGIAdapter1::QueryInterface(IDXGIAdapter)"))?;
        if let Some(output) = primary_of(&adapter) {
            return Ok(Some((adapter, output)));
        }
    }
    Ok(None)
}

/// The primary display, if it is on `adapter`: the one the desktop is
/// measured from.
fn primary_of(adapter: &IDXGIAdapter) -> Option<IDXGIOutput1> {
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    // SAFETY: a call on an adapter that is alive. It fails past the last
    // output.
    let outputs = (0..).map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok());
    outputs
        .filter_map(|output| output.cast::<IDXGIOutput1>().ok())
        .find(|output| {
            description_of(output).is_some_and(|description| {
                let corner = description.DesktopCoordinates;
                description.AttachedToDesktop.as_bool() && (corner.left, corner.top) == (0, 0)
            })
        })
}

#[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
fn description_of(output: &IDXGIOutput1) -> Option<DXGI_OUTPUT_DESC> {
    // SAFETY: a call on an output that is alive.
    unsafe { output.GetDesc() }.ok()
}

/// The graphics card `device` is on.
#[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
fn adapter_of(device: &ID3D11Device) -> Result<IDXGIAdapter, CallFailed> {
    let device: IDXGIDevice = device
        .cast()
        .map_err(failed("ID3D11Device::QueryInterface(IDXGIDevice)"))?;
    // SAFETY: a call on a device that is alive.
    unsafe { device.GetAdapter() }.map_err(failed("IDXGIDevice::GetAdapter"))
}

/// A device on `adapter`.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn device_on(adapter: &IDXGIAdapter) -> Result<ID3D11Device, CallFailed> {
    let mut device = None;
    // SAFETY: an adapter that is alive is given with the type of driver
    // that goes with one, and no software module; the device is written
    // where it is asked for.
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )
    }
    .map_err(failed("D3D11CreateDevice"))?;
    Ok(device.expect("a call that succeeds writes what it was asked for"))
}

/// The part of the desktop that `output` shows, in pixels of the display.
///
/// Asked of the settings of the display and not of the output: what that
/// says depends on whether the program told Windows that it knows of
/// scaled displays, and this does not.
#[allow(unsafe_code, reason = "GDI is reached through unsafe calls")]
fn region_of(output: &IDXGIOutput1) -> Option<Region> {
    let name = description_of(output)?.DeviceName;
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
