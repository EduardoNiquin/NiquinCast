//! What the interface says, in the language of its user.
//!
//! Each language has all of it, which the compiler sees to.

mod english;
mod spanish;

use cast_core::going::By;
use cast_core::trouble::Trouble;
use cast_identity::Rights;
use cast_local::login::Obstacle;
use cast_updates::Version;
use cast_words::Language;

use crate::model::screen::Place;

/// What is said of something that a computer can do or not.
pub(crate) struct AbilityWords {
    /// What it is called.
    pub(crate) name: &'static str,
    /// What it means that a computer cannot.
    pub(crate) without: &'static str,
}

/// What the interface says in `language`.
pub(crate) fn of(language: Language) -> &'static Words {
    match language {
        Language::English => &english::WORDS,
        Language::Spanish => &spanish::WORDS,
    }
}

/// All that the interface says.
pub(crate) struct Words {
    // The pages.
    pub(crate) computers: &'static str,
    pub(crate) this_computer: &'static str,
    pub(crate) settings: &'static str,

    // Beside them, once there is a newer version than this one.
    pub(crate) newer_version: fn(Version) -> String,
    pub(crate) see_newer_version: &'static str,

    // What more than one of them says.
    pub(crate) cancel: &'static str,
    pub(crate) forget: &'static str,
    pub(crate) yes_forget: &'static str,
    pub(crate) no_keep: &'static str,
    pub(crate) name_if_any: &'static str,
    /// What went wrong, and what the user can do.
    pub(crate) trouble: fn(Trouble) -> &'static str,

    /// By which way a stream goes.
    pub(crate) goes_by: fn(By) -> &'static str,
    /// It goes a long way, and the other computer looks for no shorter one.
    pub(crate) no_path: &'static str,

    // The computers.
    pub(crate) no_computers: &'static str,
    pub(crate) how_to_add: &'static str,
    pub(crate) add_a_computer: &'static str,
    pub(crate) connect: &'static str,
    pub(crate) full_screen: &'static str,
    pub(crate) change: &'static str,
    /// What a button does to the computer of this name, for who cannot see
    /// beside which it is.
    pub(crate) of_computer: fn(&str, &str) -> String,
    pub(crate) is_open: &'static str,
    /// How many milliseconds a picture takes from the other computer.
    pub(crate) stream_lost: &'static str,
    pub(crate) picture_takes: fn(u64) -> String,
    pub(crate) address: &'static str,
    pub(crate) address_note: &'static str,
    pub(crate) code: &'static str,
    pub(crate) add: &'static str,
    pub(crate) pairing: &'static str,
    pub(crate) wrong_address: &'static str,
    /// Of a name that a server would have to find.
    pub(crate) needs_a_server: &'static str,
    pub(crate) wrong_code: &'static str,
    pub(crate) save: &'static str,
    /// The server that a computer named when it was added, by its name and
    /// port.
    pub(crate) found_through: fn(&str) -> String,
    /// The same of one that was added without an address.
    pub(crate) found_only_through: fn(&str) -> String,
    /// Another computer is known at the address, by this name.
    pub(crate) address_taken: fn(&str) -> String,
    /// What the other computer may do at this one.
    pub(crate) may_here: &'static str,
    pub(crate) may_nothing: &'static str,
    pub(crate) may_here_note: &'static str,
    /// It is connected, and what was chosen is something else than it may do.
    pub(crate) saving_cuts_off: &'static str,
    pub(crate) asking_for_leave: &'static str,
    /// Where one is that the two know each other of already.
    pub(crate) how_to_add_known: &'static str,
    pub(crate) address_known_note: &'static str,
    pub(crate) forget_computer: fn(&str) -> String,
    pub(crate) forget_computer_note: &'static str,

    // This computer.
    pub(crate) off: &'static str,
    pub(crate) off_note: &'static str,
    pub(crate) allow: &'static str,
    pub(crate) another_port_note: &'static str,
    pub(crate) another_port: &'static str,
    pub(crate) try_again: &'static str,
    pub(crate) starting: &'static str,
    pub(crate) starting_note: &'static str,
    pub(crate) on: &'static str,
    pub(crate) on_note: &'static str,
    pub(crate) stop: &'static str,
    pub(crate) stopping: &'static str,
    /// The host runs by other settings than those that count now.
    pub(crate) other_settings: &'static str,
    pub(crate) cuts_off: &'static str,
    pub(crate) restart: &'static str,
    pub(crate) own_address: &'static str,
    pub(crate) copy: &'static str,
    pub(crate) only_here: &'static str,
    /// The firewall of Windows keeps others from the address, and a command
    /// that can be copied helps.
    pub(crate) firewall: &'static str,
    pub(crate) copy_command: &'static str,
    pub(crate) findable: &'static str,
    pub(crate) not_findable: &'static str,
    /// The desktop shows an icon while others may come in, or none.
    pub(crate) icon: &'static str,
    pub(crate) no_icon: &'static str,
    pub(crate) nobody_connected: &'static str,
    /// Who is connected, and what they may do.
    pub(crate) connected: fn(&str, Rights) -> String,
    /// How many milliseconds the way there and back takes.
    pub(crate) network_takes: fn(u64) -> String,
    pub(crate) let_in: &'static str,
    pub(crate) let_in_to: &'static str,
    /// What somebody may do.
    pub(crate) may: fn(Rights) -> &'static str,
    pub(crate) control_note: &'static str,
    pub(crate) show_code: &'static str,
    pub(crate) asking_for_code: &'static str,
    pub(crate) type_this_code: &'static str,
    /// How many minutes and seconds a code is good for.
    pub(crate) time_left: fn(u64, u64) -> String,
    pub(crate) take_code_back: &'static str,
    /// What to type in the place of the address on another network: the name.
    pub(crate) elsewhere: fn(&str) -> String,
    pub(crate) paired: fn(&str) -> String,
    pub(crate) code_unused: &'static str,
    pub(crate) who_may_come_in: &'static str,
    pub(crate) nobody_may: &'static str,
    pub(crate) see_from_here: &'static str,
    pub(crate) forget_client: fn(&str) -> String,
    pub(crate) forget_client_note: &'static str,
    /// Which screen of this computer others see.
    pub(crate) screen: &'static str,
    /// A display by its number, where it is, and its width and height.
    pub(crate) display: fn(usize, Place, (u32, u32)) -> String,
    pub(crate) display_missing: &'static str,
    pub(crate) display_note: &'static str,
    pub(crate) screen_note: &'static str,
    pub(crate) choose_screen: &'static str,
    pub(crate) desktop_asks: &'static str,
    pub(crate) screen_chosen: &'static str,
    pub(crate) screen_kept: &'static str,
    pub(crate) screen_failed: &'static str,
    pub(crate) nobody_here: &'static str,
    pub(crate) at_login: &'static str,
    pub(crate) at_login_note: &'static str,
    /// What keeps others from being let in at login.
    pub(crate) not_at_login: fn(Obstacle) -> &'static str,
    /// The system was told to, and did not.
    pub(crate) at_login_refused: &'static str,
    pub(crate) keep_awake: &'static str,
    pub(crate) keep_awake_note: &'static str,

    // The settings.
    pub(crate) picture_and_sound: &'static str,
    pub(crate) sound: &'static str,
    pub(crate) vsync: &'static str,
    pub(crate) vsync_note: &'static str,
    pub(crate) connection: &'static str,
    pub(crate) server: &'static str,
    pub(crate) server_note: &'static str,
    pub(crate) wrong_server: &'static str,
    /// The computer of this name has the server at this name and port, and this
    /// one could have it too.
    pub(crate) server_of_another: fn(&str, &str) -> String,
    pub(crate) use_server: &'static str,
    pub(crate) direct: &'static str,
    pub(crate) direct_note: &'static str,
    pub(crate) listen: &'static str,
    pub(crate) listen_note: &'static str,
    pub(crate) wrong_listen: &'static str,
    pub(crate) megabits: &'static str,
    pub(crate) megabits_note: &'static str,
    pub(crate) wrong_megabits: &'static str,
    pub(crate) version: &'static str,
    pub(crate) own_version: fn(Version) -> String,
    pub(crate) look_for_updates: &'static str,
    pub(crate) look_for_updates_note: &'static str,
    pub(crate) from_the_next_time: &'static str,
    pub(crate) what_it_can_do: &'static str,
    pub(crate) what_it_can_do_note: &'static str,
    pub(crate) try_it: &'static str,
    pub(crate) try_it_again: &'static str,
    pub(crate) trying: &'static str,
    pub(crate) as_client: &'static str,
    pub(crate) as_host: &'static str,
    pub(crate) it_can: &'static str,
    pub(crate) it_cannot: &'static str,
    /// Something that the programs do, by what they call it. They may do
    /// things that this does not know.
    pub(crate) ability: fn(&str) -> Option<AbilityWords>,
    pub(crate) show_details: &'static str,
    pub(crate) log_is_in: fn(&str) -> String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_programs_do_has_a_name_in_every_language() {
        // As the layers call it.
        let abilities = [
            "show the stream in a window",
            "decode HEVC",
            "decode H.264",
            "play sound",
            "capture the screen",
            "encode HEVC",
            "encode H.264",
            "capture what is played",
            "use the pointer and the keyboard",
            "plug in gamepads",
        ];
        for words in Language::ALL.map(of) {
            for ability in abilities {
                assert!((words.ability)(ability).is_some(), "{ability}");
            }
        }
    }
}
