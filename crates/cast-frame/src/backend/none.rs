//! A system on which no picture is held on the graphics card.

/// The graphics card on which pictures are decoded and shown. This system
/// has none that is supported.
#[derive(Debug, Clone)]
pub enum GpuDevice {}

/// A picture held on the graphics card. This system has none that is
/// supported.
#[derive(Debug)]
pub enum GpuPicture {}
