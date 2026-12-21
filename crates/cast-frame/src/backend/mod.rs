//! What a picture on the graphics card is, which depends on the system.
//!
//! Each system has its own interface to its graphics card, and a picture
//! held there is an object of that interface. Where no interface is
//! supported yet, the types have no values: no frame of that kind can be
//! made, and code that handles one is never reached.

#[cfg(target_os = "windows")]
mod d3d11;
#[cfg(not(target_os = "windows"))]
mod none;

#[cfg(target_os = "windows")]
pub use self::d3d11::{GpuDevice, GpuPicture};
#[cfg(not(target_os = "windows"))]
pub use self::none::{GpuDevice, GpuPicture};
