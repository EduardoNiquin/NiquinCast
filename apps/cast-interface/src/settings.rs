//! The few things that the user sets, and how they are kept.

use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;

use cast_identity::KnownHost;
use cast_local::{ClientOrder, HostOrder, PORT};
use cast_rendezvous::ServerAddress;
use serde::{Deserialize, Serialize};

/// The most megabits a second that the programs take without being told.
const MEGABITS: NonZeroU32 = NonZeroU32::new(20).unwrap();

/// What the user sets. One that the file does not name is as on a first
/// start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a setting of its own"
)]
pub(crate) struct Settings {
    /// Where this computer listens while others may come in.
    pub(crate) listen: SocketAddr,
    /// Whether this computer looks for a shorter way to others that are far.
    /// It was once kept as `direct` and off unless somebody turned it on, which
    /// is no longer what a file with that says.
    pub(crate) direct_path: bool,
    /// The server through which computers find each other that are not on one
    /// network, if there is one.
    #[serde(with = "as_written")]
    pub(crate) server: Option<ServerAddress>,
    /// Whether sound goes with the picture.
    pub(crate) sound: bool,
    /// Whether each frame waits for the display.
    pub(crate) vsync: bool,
    /// The most megabits a second that this computer sends.
    pub(crate) megabits: NonZeroU32,
    /// Whether this computer is kept from going to sleep while others may come
    /// in, and not only while somebody is connected.
    pub(crate) keep_awake: bool,
    /// The display that others see, by its id, where a program chooses that.
    /// None is the main one.
    pub(crate) display: Option<String>,
    /// Whether to ask now and then if there is a newer version.
    pub(crate) look_for_updates: bool,
}

impl Default for Settings {
    /// Unlike `cast-host`, it listens on the network: its user has said with
    /// a button that others may come in.
    fn default() -> Self {
        Self {
            listen: (Ipv4Addr::UNSPECIFIED, PORT).into(),
            direct_path: true,
            server: None,
            sound: true,
            vsync: true,
            megabits: MEGABITS,
            keep_awake: false,
            display: None,
            look_for_updates: true,
        }
    }
}

impl Settings {
    /// Those in the file that holds `text`.
    pub(crate) fn read(text: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(text)
    }

    /// What a file with them holds.
    pub(crate) fn written(&self) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
        Ok(serde_json::to_vec_pretty(self)?)
    }

    /// How a host is to run with them.
    pub(crate) fn host_order(&self) -> HostOrder {
        HostOrder {
            listen: self.listen,
            direct: self.direct_path,
            server: self.server.as_ref().map(ToString::to_string),
            sound: self.sound,
            megabits: self.megabits,
            keep_awake: self.keep_awake,
            display: self.display.clone(),
        }
    }

    /// How a client is to show `host` with them. One that named the server
    /// through which it is found is looked for through that: it is where that
    /// host is, whichever server this computer has.
    pub(crate) fn client_order(&self, host: &KnownHost, full_screen: bool) -> ClientOrder {
        let own = || self.server.as_ref().map(ToString::to_string);
        ClientOrder {
            address: host.address.clone(),
            direct: self.direct_path,
            server: host.server.clone().or_else(own),
            sound: self.sound,
            vsync: self.vsync,
            full_screen,
        }
    }
}

/// The address of a server in a file: as the server prints it.
mod as_written {
    use cast_rendezvous::ServerAddress;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    #[allow(clippy::ref_option, reason = "it is what serde gives")]
    pub(super) fn serialize<S: Serializer>(
        server: &Option<ServerAddress>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let written = server.as_ref().map(ToString::to_string);
        written.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<ServerAddress>, D::Error> {
        let written = Option::<String>::deserialize(deserializer)?;
        let server = written.map(|text| text.parse()).transpose();
        server.map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{SERVER, a_host};

    #[test]
    fn settings_are_read_as_they_were_written() {
        let settings = Settings {
            listen: "192.0.2.1:5000".parse().unwrap(),
            direct_path: false,
            server: Some(SERVER.parse().unwrap()),
            sound: false,
            vsync: false,
            megabits: NonZeroU32::new(35).unwrap(),
            keep_awake: true,
            display: Some("ABC1234#5&1a2b3c4d&0&UID4353".to_owned()),
            look_for_updates: false,
        };

        let text = settings.written().unwrap();

        assert_eq!(Settings::read(&text).unwrap(), settings);
    }

    #[test]
    fn a_setting_that_the_file_does_not_name_is_as_on_a_first_start() {
        let read = Settings::read(br#"{"sound": false, "of a later version": 1}"#).unwrap();

        let expected = Settings {
            sound: false,
            ..Settings::default()
        };
        assert_eq!(read, expected);
    }

    #[test]
    fn who_never_turned_the_direct_path_on_has_it_now_and_who_turns_it_off_does_not() {
        let before = Settings::read(br#"{"direct": false}"#).unwrap();
        assert!(
            before.host_order().direct
                && before.client_order(&a_host("desk:1", None), false).direct
        );

        let off = Settings {
            direct_path: false,
            ..before
        };
        let read = Settings::read(&off.written().unwrap()).unwrap();
        assert!(
            !read.host_order().direct && !read.client_order(&a_host("desk:1", None), false).direct
        );
    }

    #[test]
    fn the_display_that_was_chosen_is_named_to_a_host() {
        let settings = Settings {
            display: Some("one".to_owned()),
            ..Settings::default()
        };

        assert_eq!(settings.host_order().display.as_deref(), Some("one"));
        assert_eq!(Settings::default().host_order().display, None);
    }

    #[test]
    fn a_server_is_named_to_both_programs() {
        let settings = Settings {
            server: Some(SERVER.parse().unwrap()),
            ..Settings::default()
        };

        let named = Some(SERVER.to_owned());
        assert_eq!(settings.host_order().server, named);
        assert_eq!(
            settings.client_order(&a_host("desk:1", None), false).server,
            named
        );
    }

    #[test]
    fn a_computer_that_named_its_server_is_looked_for_there_and_this_one_is_not_found_there() {
        let theirs = SERVER.replace("find", "theirs");
        let host = KnownHost {
            server: Some(theirs.clone()),
            ..a_host("desk:1", None)
        };
        let own = Settings {
            server: Some(SERVER.parse().unwrap()),
            ..Settings::default()
        };

        for settings in [Settings::default(), own.clone()] {
            let order = settings.client_order(&host, false);
            assert_eq!(order.server.as_ref(), Some(&theirs));
        }
        assert_eq!(own.host_order().server.as_deref(), Some(SERVER));
        assert_eq!(Settings::default().host_order().server, None);
    }
}
