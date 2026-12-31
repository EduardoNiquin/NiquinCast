//! Codec implementations.

#[cfg(all(target_os = "linux", any(feature = "nvdec", feature = "nvenc")))]
mod cuda;
mod decoding;
#[cfg(feature = "ffmpeg")]
mod ffmpeg;
#[cfg(any(
    feature = "nvenc",
    all(feature = "mediafoundation", any(target_os = "windows", test))
))]
mod fitting;
mod in_turn;
#[cfg(all(feature = "mediafoundation", any(target_os = "windows", test)))]
mod mediafoundation;
#[cfg(test)]
#[cfg(any(
    all(target_os = "linux", feature = "nvenc", feature = "nvdec"),
    all(target_os = "windows", feature = "mediafoundation", feature = "ffmpeg")
))]
mod moving;
#[cfg(all(target_os = "linux", feature = "nvdec"))]
mod nvdec;
#[cfg(feature = "nvenc")]
mod nvenc;
pub mod raw;
#[cfg(test)]
#[cfg(any(
    feature = "ffmpeg",
    feature = "nvenc",
    all(target_os = "linux", feature = "nvdec")
))]
mod testdata;
mod trial;

use cast_core::ability::Ability;
#[cfg(any(
    feature = "nvenc",
    all(feature = "mediafoundation", target_os = "windows")
))]
use cast_core::{ability::Way, app};
use cast_frame::{Codec, GpuDevice};

pub use self::decoding::{decoders, decoding_abilities};
use crate::{Encoder, Target};

/// The video codecs an encoder is looked for, most wanted first.
const ENCODED: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// The encoders of this machine's hardware.
#[derive(Debug, Clone)]
pub struct Hardware {
    codecs: Vec<Codec>,
    card: Card,
    /// What came of each backend that was tried.
    abilities: Vec<Ability>,
}

/// The graphics card the encoders of this machine encode on, and take
/// pictures on, by the interface it is reached through.
#[derive(Debug, Clone)]
enum Card {
    #[cfg(feature = "nvenc")]
    Nvenc(nvenc::Device),
    #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
    MediaFoundation {
        device: mediafoundation::Device,
        /// Whether its encoders keep long-term references.
        long_term: bool,
    },
    None,
}

impl Hardware {
    /// Finds out which codecs the hardware of this machine encodes, by
    /// trying each on the graphics card it opens for them. That takes a
    /// moment, and is done once.
    ///
    /// NVENC is looked for first, and then, on Windows, what the driver of
    /// any card brings. A build without a backend, like a machine without
    /// such hardware, finds none.
    #[must_use]
    pub fn probe() -> Self {
        let tried = Tried::default();
        #[cfg(feature = "nvenc")]
        let tried = {
            let device = nvenc::Device::open().inspect_err(|failure| {
                tracing::info!(%failure, "this machine has no graphics card that NVENC encodes on");
            });
            let (tried, codecs) = tried.with("NVENC", |codec| match &device {
                Ok(device) => nvenc::try_out(device, codec)
                    .map(|()| "on an NVIDIA card".to_owned())
                    .map_err(|failure| app::chain(&failure)),
                Err(failure) => Err(app::chain(failure)),
            });
            // A card that encodes nothing is not held.
            if let Some(device) = device.ok().filter(|_| !codecs.is_empty()) {
                return tried.found(codecs, Card::Nvenc(device));
            }
            tried
        };
        #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
        let tried = {
            let device = mediafoundation::Device::open().inspect_err(|failure| {
                tracing::info!(%failure, "this machine has no graphics card that Media Foundation encodes on");
            });
            let (tried, codecs) = tried.with("Media Foundation", |codec| match &device {
                Ok(device) => device.name(codec).map(str::to_owned).ok_or_else(|| {
                    "the driver of the card that is used brings no encoder that works".to_owned()
                }),
                Err(failure) => Err(app::chain(failure)),
            });
            if let Ok(device) = device {
                let long_term = false;
                return tried.found(codecs, Card::MediaFoundation { device, long_term });
            }
            tried
        };
        tried.found(Vec::new(), Card::None)
    }

    /// What this machine encodes, and by which backend, as it was found out:
    /// those after the first that works were not tried.
    #[must_use]
    pub fn abilities(&self) -> &[Ability] {
        &self.abilities
    }

    /// Lets the encoders that have no other way back from a lost frame than
    /// a keyframe keep long-term references for it: those of Media
    /// Foundation. Not every decoder takes a stream that has them (ADR
    /// 0058), so they keep none unless this is called. Others do as they
    /// did.
    ///
    /// Windows describes them for H.264 alone, so such a card encodes nothing
    /// else from then on, if it encodes that.
    #[must_use]
    pub fn with_long_term_references(self) -> Self {
        match self.card {
            #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
            Card::MediaFoundation { device, .. } => Self {
                codecs: with_references(self.codecs),
                card: Card::MediaFoundation {
                    device,
                    long_term: true,
                },
                ..self
            },
            card => Self { card, ..self },
        }
    }

    /// Finds the graphics card anew if it was lost, as when its driver has
    /// started anew: encoders that are made from then on work again. Does
    /// nothing while the card is there. NVENC does not say that its card was
    /// lost.
    ///
    /// # Errors
    ///
    /// Returns [`CardNotBack`] while it does not encode what it did.
    pub fn regain_card(&mut self) -> Result<(), CardNotBack> {
        let is_lost = match &self.card {
            #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
            Card::MediaFoundation { device, .. } => device.is_lost(),
            _ => false,
        };
        if is_lost {
            self.regain_from(Self::probe())?;
            tracing::info!("the graphics card was lost and is back");
        }
        Ok(())
    }

    /// Goes on with what was `found` in the place of this, and as this was
    /// told to.
    fn regain_from(&mut self, found: Self) -> Result<(), CardNotBack> {
        let long_term = match &self.card {
            #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
            Card::MediaFoundation { long_term, .. } => *long_term,
            _ => false,
        };
        let found = if long_term {
            found.with_long_term_references()
        } else {
            found
        };
        // Clients were told of these codecs.
        if found.codecs != self.codecs {
            return Err(CardNotBack);
        }
        *self = found;
        Ok(())
    }

    /// The codecs that were found, most wanted first.
    #[must_use]
    pub fn codecs(&self) -> &[Codec] {
        &self.codecs
    }

    /// The graphics card the encoders of this hardware take pictures on,
    /// if they take any: a capturer that puts its pictures there spares
    /// them the way through memory (ADR 0031).
    #[must_use]
    pub fn gpu_device(&self) -> Option<GpuDevice> {
        match &self.card {
            #[cfg(feature = "nvenc")]
            Card::Nvenc(device) => Some(device.gpu_device()),
            #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
            Card::MediaFoundation { device, .. } => Some(device.gpu_device()),
            Card::None => None,
        }
    }

    /// An encoder of each codec that was found, most wanted first, for a
    /// stream of `target`. An encoder holds nothing of the hardware until
    /// it encodes.
    #[must_use]
    pub fn encoders(&self, target: Target) -> Vec<Box<dyn Encoder>> {
        let encoder = |codec: &Codec| -> Option<Box<dyn Encoder>> {
            match &self.card {
                #[cfg(feature = "nvenc")]
                Card::Nvenc(device) => {
                    let encoder = nvenc::NvencEncoder::of(*codec, target, device.clone())?;
                    Some(Box::new(encoder))
                }
                #[cfg(all(feature = "mediafoundation", target_os = "windows"))]
                Card::MediaFoundation { device, long_term } => {
                    let encoder = mediafoundation::MediaFoundationEncoder::new(
                        device.clone(),
                        *codec,
                        target,
                        *long_term && *codec == Codec::H264,
                    );
                    Some(Box::new(encoder))
                }
                Card::None => {
                    let _ = (codec, target);
                    None
                }
            }
        };
        self.codecs.iter().filter_map(encoder).collect()
    }
}

/// The graphics card of the encoders was lost, and does not encode again yet.
#[derive(Debug, thiserror::Error)]
#[error("the graphics card was lost, and does not encode again yet")]
pub struct CardNotBack;

/// What came of the backends tried so far, for each codec of [`ENCODED`].
struct Tried(Vec<Ability>);

impl Default for Tried {
    fn default() -> Self {
        let untried = |codec| Ability {
            what: format!("encode {}", name_of(codec)),
            ways: Vec::new(),
        };
        Self(ENCODED.into_iter().map(untried).collect())
    }
}

impl Tried {
    /// Tries `backend` with each codec, which `outcome_of` says how it encodes
    /// or why it does not, and also returns those it encodes.
    #[cfg(any(
        feature = "nvenc",
        all(feature = "mediafoundation", target_os = "windows")
    ))]
    fn with(
        mut self,
        backend: &'static str,
        mut outcome_of: impl FnMut(Codec) -> Result<String, String>,
    ) -> (Self, Vec<Codec>) {
        let mut works = Vec::new();
        for (codec, ability) in ENCODED.into_iter().zip(&mut self.0) {
            let outcome = outcome_of(codec);
            if outcome.is_ok() {
                works.push(codec);
            }
            ability.ways.push(Way {
                backend: backend.into(),
                outcome,
            });
        }
        (self, works)
    }

    /// The hardware that was settled on.
    fn found(self, codecs: Vec<Codec>, card: Card) -> Hardware {
        Hardware {
            codecs,
            card,
            abilities: self.0,
        }
    }
}

/// Those of `codecs` that a card of Media Foundation encodes when it is to
/// keep long-term references: H.264 alone, if it is among them.
#[cfg(any(all(feature = "mediafoundation", target_os = "windows"), test))]
fn with_references(mut codecs: Vec<Codec>) -> Vec<Codec> {
    if codecs.contains(&Codec::H264) {
        codecs.retain(|codec| *codec == Codec::H264);
    }
    codecs
}

/// What people call `codec`.
const fn name_of(codec: Codec) -> &'static str {
    match codec {
        Codec::Raw => "raw pixels",
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn a_machine_says_what_it_encodes_whether_or_not_it_has_a_card() {
        let target = Target {
            bitrate: NonZeroU32::new(2_000_000).unwrap(),
            frame_rate: NonZeroU32::new(60).unwrap(),
        };

        #[cfg(feature = "nvenc")]
        let _alone = nvenc::alone();
        // Where there is no card this is the way every start of a host
        // goes: asking must fail quietly, encoder by encoder.
        let hardware = Hardware::probe();

        let known = [Codec::Hevc, Codec::H264];
        let found = hardware.codecs();
        assert!(
            found.iter().all(|codec| known.contains(codec)),
            "found {found:?}"
        );
        let made: Vec<Codec> = hardware
            .encoders(target)
            .iter()
            .map(|encoder| encoder.codec())
            .collect();
        assert_eq!(made, found);
        let said = hardware
            .abilities()
            .iter()
            .filter(|ability| ability.ways.iter().any(|way| way.outcome.is_ok()));
        assert_eq!(said.count(), found.len());
        // Where it found any, they take pictures on the card it holds.
        assert_eq!(hardware.gpu_device().is_some(), !found.is_empty());
    }

    #[test]
    fn a_card_is_back_once_it_encodes_what_it_did() {
        let found = |codecs: &[Codec]| Tried::default().found(codecs.to_vec(), Card::None);
        let mut hardware = found(&[Codec::H264]);

        assert!(hardware.regain_from(found(&[])).is_err());
        assert_eq!(hardware.codecs(), [Codec::H264]);
        hardware.regain_from(found(&[Codec::H264])).unwrap();

        // One that is there is not looked for: here it would not be found.
        hardware.regain_card().unwrap();
        assert_eq!(hardware.codecs(), [Codec::H264]);
    }

    #[test]
    fn a_card_that_is_to_keep_long_term_references_encodes_h264_if_it_can() {
        let kept = |codecs: &[Codec]| with_references(codecs.to_vec());

        assert_eq!(kept(&[Codec::Hevc, Codec::H264]), [Codec::H264]);
        assert_eq!(kept(&[Codec::Hevc]), [Codec::Hevc]);
    }

    #[cfg(feature = "nvenc")]
    #[test]
    fn a_backend_is_noted_with_each_codec_whether_or_not_it_encodes_it() {
        let (tried, first) = Tried::default().with("one", |_| Err("no card".to_owned()));
        let (tried, second) = tried.with("two", |codec| {
            let encodes = codec == Codec::H264;
            encodes
                .then(|| "well".to_owned())
                .ok_or_else(|| "not it".to_owned())
        });
        let hardware = tried.found(second, Card::None);

        assert_eq!(first, []);
        assert_eq!(hardware.codecs(), [Codec::H264]);
        let way = |backend: &'static str, outcome| Way {
            backend: backend.into(),
            outcome,
        };
        let no_card = || way("one", Err("no card".to_owned()));
        assert_eq!(
            hardware.abilities(),
            [
                Ability {
                    what: "encode HEVC".to_owned(),
                    ways: vec![no_card(), way("two", Err("not it".to_owned()))],
                },
                Ability {
                    what: "encode H.264".to_owned(),
                    ways: vec![no_card(), way("two", Ok("well".to_owned()))],
                },
            ]
        );
    }
}
