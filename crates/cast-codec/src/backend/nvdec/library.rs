//! NVDEC's library, which the card's driver brings: loaded once, when a
//! decoder is first looked for, and kept for as long as the program runs.

#![allow(
    unsafe_code,
    reason = "every function in this module loads the library"
)]

use std::sync::OnceLock;

use super::api::Functions;

const NAME: &str = "libnvcuvid.so.1";

/// The functions of NVDEC's interface, and the library that holds them.
pub(super) struct Interface {
    pub(super) functions: Functions,
    /// What the functions are in: never unloaded.
    _library: libloading::Library,
}

// SAFETY: the table holds functions of the driver, which may be called
// from any thread, and does not change once it is filled.
unsafe impl Send for Interface {}
// SAFETY: as above.
unsafe impl Sync for Interface {}

impl Interface {
    /// The interface, loaded the first time it is asked for. A machine
    /// without the library is asked once.
    pub(super) fn get() -> Result<&'static Self, LoadError> {
        static LOADED: OnceLock<Result<Interface, LoadError>> = OnceLock::new();
        LOADED
            .get_or_init(Self::load)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn load() -> Result<Self, LoadError> {
        // SAFETY: loading the decoder's library of the driver runs its
        // initialization, which asks nothing of its caller.
        let library = unsafe { libloading::Library::new(NAME) }
            .map_err(|failure| LoadError::Library(failure.to_string()))?;
        /// Looks `name` up in the library, as a function of the type it is
        /// assigned to.
        macro_rules! function {
            ($name:literal) => {{
                // SAFETY: the name is that of a function of the library with
                // the signature of the field it fills, as `cuviddec.h` and
                // `nvcuvid.h` declare it.
                let symbol = unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|_| LoadError::Missing($name))?;
                *symbol
            }};
        }
        Ok(Self {
            functions: Functions {
                capabilities: function!("cuvidGetDecoderCaps"),
                create_decoder: function!("cuvidCreateDecoder"),
                destroy_decoder: function!("cuvidDestroyDecoder"),
                decode: function!("cuvidDecodePicture"),
                status: function!("cuvidGetDecodeStatus"),
                map: function!("cuvidMapVideoFrame64"),
                unmap: function!("cuvidUnmapVideoFrame64"),
                create_parser: function!("cuvidCreateVideoParser"),
                parse: function!("cuvidParseVideoData"),
                destroy_parser: function!("cuvidDestroyVideoParser"),
            },
            _library: library,
        })
    }
}

/// Why NVDEC's interface could not be loaded.
#[derive(Debug, Clone, thiserror::Error)]
pub(in crate::backend) enum LoadError {
    /// The library could not be loaded: the machine has no NVIDIA driver,
    /// or one without its decoder.
    #[error("{NAME} could not be loaded: {0}")]
    Library(String),
    /// The library lacks a function that is called: it is an old one.
    #[error("{NAME} has no {0}")]
    Missing(&'static str),
}
