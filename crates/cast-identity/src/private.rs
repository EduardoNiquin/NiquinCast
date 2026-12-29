//! Files and directories that only the user of this machine can read, which
//! is all that keeps the others from what is in them.

pub use crate::backend::private_dir::make as make_dir;
pub use crate::backend::private_file::{open_to_lock, write};
