//! Finds the display to show of a Windows desktop, and asks to duplicate it.

use std::time::Instant;

use cast_core::displays::Display;
use cast_frame::GpuDevice;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
};
use windows::core::Interface;

use super::choice::Choice;
use super::displays::{self, Name};
use super::duplication::{Duplicated, Source};
use super::failed::{CallFailed, failed};
use super::follow::{Desktop, Failure};
use super::naming::text;

/// The display that is chosen, or the main one while that is not there.
/// Which it is, is looked up each time it is asked for.
#[derive(Debug)]
pub(super) struct ChosenDisplay {
    choice: Choice,
    /// The card of the encoder, until pictures are kept to memory.
    encoders: Option<GpuDevice>,
    /// A device made here, for a display that is on another card or when
    /// there is no encoder's.
    own: Option<ID3D11Device>,
    epoch: Instant,
}

impl ChosenDisplay {
    /// The display of `choice`, its pictures on `encoders` where it is on that
    /// card. Their timestamps count from `epoch`.
    pub(super) const fn new(choice: Choice, encoders: Option<GpuDevice>, epoch: Instant) -> Self {
        Self {
            choice,
            encoders,
            own: None,
            epoch,
        }
    }

    /// The display and a device on the card it is on.
    fn find(&mut self) -> Result<Found, Failure> {
        let (names, displays) = self::displays();
        let shown = self.choice.show(&displays);
        let shown = shown.ok_or_else(|| Failure::Away(NoDisplay.into()))?;
        let name = names[shown];
        tracing::debug!(display = ?displays[shown], "the display that is shown");
        if let Some(device) = self.encoders.as_ref().map(GpuDevice::device)
            && let Some(output) = output_of(&adapter_of(device)?, &name)
        {
            return Ok(Found {
                name,
                output,
                device: device.clone(),
                on_card: true,
            });
        }
        if let Some(device) = &self.own
            && let Some(output) = output_of(&adapter_of(device)?, &name)
        {
            return Ok(Found {
                name,
                output,
                device: device.clone(),
                on_card: false,
            });
        }
        let (adapter, output) = search(&name)?.ok_or_else(|| Failure::Away(NoDisplay.into()))?;
        let device = device_on(&adapter)?;
        self.own = Some(device.clone());
        Ok(Found {
            name,
            output,
            device,
            on_card: false,
        })
    }
}

impl Desktop for ChosenDisplay {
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
            name,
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
            region: displays::region_of(&name),
            epoch: self.epoch,
        }))
    }

    fn keep_to_memory(&mut self) -> bool {
        self.encoders.take().is_some()
    }

    fn turn_to_the_next(&mut self) -> bool {
        self.choice.go_on(&displays().1)
    }

    fn turn_to(&mut self, id: &str) -> bool {
        self.choice.turn_to(id, &displays().1)
    }

    fn shown(&self) -> Option<&str> {
        self.choice.shown()
    }
}

/// The displays there are, and what Windows calls each.
fn displays() -> (Vec<Name>, Vec<Display>) {
    displays::attached().into_iter().unzip()
}

/// A display that was found.
struct Found {
    name: Name,
    output: IDXGIOutput1,
    device: ID3D11Device,
    /// Whether the device is the encoder's.
    on_card: bool,
}

/// No display is part of the desktop, as when the only one is unplugged.
#[derive(Debug, thiserror::Error)]
#[error("the desktop has no display, or not the one that its settings name")]
struct NoDisplay;

/// Looks through every graphics card for the display called `name`.
#[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
fn search(name: &Name) -> Result<Option<(IDXGIAdapter, IDXGIOutput1)>, CallFailed> {
    // SAFETY: makes an object of its own, for which nothing has to be ready.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(failed("CreateDXGIFactory1"))?;
    // SAFETY: a call on a factory that is alive. It fails past the last one.
    let adapters = (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok());
    for adapter in adapters {
        let adapter = adapter
            .cast()
            .map_err(failed("IDXGIAdapter1::QueryInterface(IDXGIAdapter)"))?;
        if let Some(output) = output_of(&adapter, name) {
            return Ok(Some((adapter, output)));
        }
    }
    Ok(None)
}

/// The display called `name`, if it is on `adapter` and part of the desktop.
fn output_of(adapter: &IDXGIAdapter, name: &Name) -> Option<IDXGIOutput1> {
    let name = text(name);
    #[allow(unsafe_code, reason = "DXGI is reached through unsafe calls")]
    // SAFETY: a call on an adapter that is alive. It fails past the last
    // output.
    let outputs = (0..).map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok());
    outputs
        .filter_map(|output| output.cast::<IDXGIOutput1>().ok())
        .find(|output| {
            description_of(output).is_some_and(|description| {
                description.AttachedToDesktop.as_bool() && text(&description.DeviceName) == name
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
