//! The displays that a machine could show to others, for a program that has
//! its user choose among them (ADR 0079).

use serde::{Deserialize, Serialize};

/// What there is to choose from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Displays {
    /// The desktop asks its user itself, and tells no program what there is.
    AskedByTheDesktop,
    /// One of these, which a program names. There may be none.
    OneOf(Vec<Display>),
}

/// A display that is part of the desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    /// By which it is known, also after the machine was started again or it
    /// was unplugged for a while. It means nothing to a user.
    pub id: String,
    /// Whether it is the main one, from whose corner the others are measured.
    pub is_main: bool,
    /// Its left edge, in pixels from that of the main one.
    pub x: i32,
    /// Its top edge, in the same way.
    pub y: i32,
    /// Its width, in pixels.
    pub width: u32,
    /// Its height, in pixels.
    pub height: u32,
}
