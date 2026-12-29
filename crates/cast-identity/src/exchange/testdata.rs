//! One whole exchange, as a program that shares no code with this one works
//! it out: `testdata/exchange.py` in this crate prints these values, after
//! it has checked itself against a published exchange of python-spake2.

/// The code of both sides.
pub(super) const CODE: &str = "48217730";

/// The fingerprint of the client and the one of the host are of this byte.
pub(super) const CLIENT: u8 = 0x0C;
pub(super) const HOST: u8 = 0x05;

/// The byte that is all that each side draws at random.
pub(super) const CLIENT_RANDOM: u8 = 0x11;
pub(super) const HOST_RANDOM: u8 = 0x22;

pub(super) const CLIENT_SHARE: &str =
    "41ab14e9ed14934209be6245f4655ef37b1abe3b356fe5bd2f990d114ac875d001";
pub(super) const HOST_SHARE: &str =
    "42b3683677bc098bbc2795219fa3d913b3e07188d9434195826afa909d1c0315a2";
pub(super) const CLIENT_PROOF: &str =
    "11b187aca3711f7ef491bb29974d232fb0f03d16875ecf1958f501f66051cb6f";
pub(super) const HOST_PROOF: &str =
    "735141d3eb00cb384bee5b7e6b16370eae659528e0d42ac64f27111b5f2f58d1";
