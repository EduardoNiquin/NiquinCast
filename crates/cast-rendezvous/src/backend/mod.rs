//! What differs from one system to another.

#[cfg(not(target_os = "linux"))]
mod elsewhere;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(crate) use self::elsewhere::hold_back_no_more_than;
#[cfg(target_os = "linux")]
pub(crate) use self::linux::hold_back_no_more_than;
