//! What a picture on the graphics card is, which depends on the system.
//!
//! Each system has its own interface to its graphics card, and a picture
//! held there is an object of that interface: on Windows a texture of
//! Direct3D 11, which a decoder makes for a renderer and a capturer for an
//! encoder; on Linux memory of CUDA, which a capturer fills for an encoder,
//! or a decoder for a renderer. Where no interface is supported yet, the
//! types have no values: no frame of that kind can be made, and code that
//! handles one is never reached.

#[cfg(target_os = "linux")]
mod cuda;
#[cfg(target_os = "windows")]
mod d3d11;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod none;

#[cfg(target_os = "linux")]
pub use self::cuda::{GpuDevice, GpuLayout, GpuPicture};
#[cfg(target_os = "windows")]
pub use self::d3d11::{GpuDevice, GpuPicture};
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub use self::none::{GpuDevice, GpuPicture};
