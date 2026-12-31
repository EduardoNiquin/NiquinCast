//! What the interface says in English.

use cast_core::going::By;
use cast_identity::Rights;
use cast_local::login::Obstacle;
use cast_words::Language;

use super::{AbilityWords, Words};
use crate::model::screen::Place;

pub(super) const WORDS: Words = Words {
    computers: "Computers",
    this_computer: "This computer",
    settings: "Settings",

    newer_version: |version| format!("There is a new version: NiquinCast {version}"),
    see_newer_version: "See it on GitHub",

    cancel: "Cancel",
    forget: "Forget",
    yes_forget: "Yes, forget",
    no_keep: "No",
    name_if_any: "Name (optional)",
    trouble: Language::English.words().trouble,

    goes_by: |way| match way {
        By::Address => "The connection goes by the address of the computer.",
        By::DirectPath => "The connection goes by a direct path between the two computers.",
        By::Server => "The connection goes through your server.",
    },
    no_path: "There may be a shorter way, but the other computer has the direct path turned off. \
              Turn it on there, in Settings.",

    no_computers: "No computers yet",
    how_to_add: "On the computer you want to see, open NiquinCast, go to “This computer” and \
                 choose “Let somebody in”. It gives you an address and a code.",
    add_a_computer: "Add a computer",
    connect: "Connect",
    full_screen: "Full screen",
    change: "Change",
    of_computer: |what, name| format!("{what}: {name}"),
    is_open: "Open in a window of its own",
    stream_lost: "The connection was lost, and is made again.",
    picture_takes: |millis| format!("The picture is about {millis} ms late."),
    address: "Address",
    address_note: "The one that the other computer shows beside the code. On another network, the \
                   number that it shows for that.",
    code: "Code",
    add: "Add",
    pairing: "Talking to the other computer…",
    wrong_address: "That is not an address. It mostly looks like 192.0.2.10.",
    needs_a_server: "Such a number is for your server to look up, and this computer has none. Write \
                     it in Settings, the same as on the other computer.",
    wrong_code: "A code has eight digits.",
    save: "Save",
    found_through: |at| {
        format!(
            "If it does not answer there, it is looked for through its server, {at}, which learns \
             then that you look for it."
        )
    },
    found_only_through: |at| {
        format!(
            "It is looked for through its server, {at}, which learns then that you look for it."
        )
    },
    address_taken: |name| {
        format!(
            "You know “{name}” at that address already, which is another computer. If that has \
             changed, forget that one first."
        )
    },
    may_here: "What it may do at this computer",
    may_nothing: "Nothing",
    may_here_note: "The two know each other, so it needs no code. To see this one from there, choose \
                    “See it from here” on its page “This computer”.",
    saving_cuts_off: "It is connected to this computer just now, and saving ends its connection. If it \
                      may still come in, it is back in a moment.",
    asking_for_leave: "Saving. Your desktop may ask you whether to allow it…",
    address_known_note: "The one that the other computer shows on its page “This computer”.",
    how_to_add_known: "The two know each other, so you need no code. On the other computer, go to \
                       “Computers”, choose “Change” beside this one and say what this one may do \
                       there.",
    forget_computer: |name| format!("Forget “{name}”?"),
    forget_computer_note: "To see it again you will need a new code.",

    off: "Nobody can get into this computer",
    off_note: "If you allow it, only the computers that you have let in with a code can.",
    allow: "Allow access",
    another_port_note: "NiquinCast can use another one. The address of this computer changes then, \
                        and whoever connects by it has to add this computer again.",
    another_port: "Use another port",
    try_again: "Try again",
    starting: "Getting ready…",
    starting_note: "Your desktop may ask you which screen to share.",
    on: "This computer can be reached",
    on_note: "It stays so when you close this window.",
    stop: "Stop allowing it",
    stopping: "Closing access…",
    other_settings: "Access is still open with other settings than you have now.",
    cuts_off: "Starting it again cuts off who is connected.",
    restart: "Start it again with these",
    own_address: "Address of this computer",
    copy: "Copy",
    only_here: "Only this very computer reaches that address. Change it in Settings.",
    firewall: "The firewall of Windows lets nobody reach that address. An administrator can change \
               it: open PowerShell as an administrator, paste the command and press Enter.",
    copy_command: "Copy the command",
    findable: "On other networks it is found through your server.",
    not_findable: "Your server does not answer, so this computer is not found from other networks. \
                   It is tried again until it does.",
    icon: "An icon beside the clock shows it, and lets you stop it too.",
    no_icon: "Your desktop shows no icon while access is open. A notification says when \
              somebody comes in.",
    nobody_connected: "Nobody is connected.",
    connected: Language::English.words().host.connected,
    network_takes: |millis| format!("The network takes about {millis} ms there and back."),
    let_in: "Let somebody in",
    let_in_to: "What may they do?",
    may: |may| match may {
        Rights::Watch => "Watch only",
        Rights::Control => "Watch and control",
    },
    control_note: "Whoever controls it uses the mouse and the keyboard as if they sat here.",
    show_code: "Show the code",
    asking_for_code: "Asking for the code. Your desktop may ask you whether to allow it…",
    type_this_code: "Type this on the other computer",
    time_left: |minutes, seconds| format!("Good for {minutes}:{seconds:02}"),
    take_code_back: "Take the code back",
    elsewhere: |name| format!("On another network, type {name} instead of the address."),
    paired: |name| format!("{name} can come in now, and will not need a code again."),
    code_unused: "That code is no longer good. Ask for another if you need one.",
    who_may_come_in: "Who may come in",
    nobody_may: "Nobody yet.",
    see_from_here: "See it from here",
    forget_client: |name| format!("Forget “{name}”?"),
    forget_client_note: "It will not get in again without a new code. If it is connected, it is \
                         cut off.",
    screen: "Which screen they see",
    display: |number, place, (width, height)| {
        let place = match place {
            Place::Main => "the main one",
            Place::Left => "on the left",
            Place::Right => "on the right",
            Place::Above => "above",
            Place::Below => "below",
        };
        format!("{number}: {place}, {width} × {height}")
    },
    display_missing: "The one that you chose is not connected. The main one is seen meanwhile.",
    display_note: "Whoever controls this computer can go to the next one while they are connected, \
                   with Ctrl+Alt+Shift+D.",
    screen_note: "They see the one that you chose when your desktop asked you.",
    choose_screen: "Choose another",
    desktop_asks: "Choose it in the window that your desktop has opened.",
    screen_chosen: "They will see the one that you chose from the next time somebody connects.",
    screen_kept: "You chose none, so they still see the one from before.",
    screen_failed: "The one that you chose cannot be shown, so they still see the one from before. \
                    Choose again, or see in the log what went wrong.",
    nobody_here: "While nobody is here",
    at_login: "Allow access when I log in",
    at_login_note: "From the next time on, with the settings that you have then, and the icon will \
                    say so. Nobody can come in before somebody has logged in to this computer, nor \
                    on Windows while its screen is locked. If the desktop asks which screen to \
                    share, somebody has to answer here.",
    not_at_login,
    at_login_refused: "The system has not changed it.",
    keep_awake: "Keep it from going to sleep while others may come in",
    keep_awake_note: "While somebody is connected it does not go to sleep by itself; with this, \
                      neither does it while it waits. Its screen may still turn off and be locked. \
                      Sending it to sleep by hand or closing the lid works as ever, and on battery \
                      Windows may do so anyway.",

    picture_and_sound: "Picture and sound",
    sound: "Send and play sound",
    vsync: "Wait for the display with each picture",
    vsync_note: "Without this the picture comes a little sooner, but it may tear.",
    connection: "Connection",
    server: "Server that finds your computers (optional)",
    server_note: "With one, computers on any network find each other, also to be added with a code. \
                  Write the line that cast-signal shows when it starts. Whoever is let in with \
                  a code from then on gets it from this computer, and uses it to find this one \
                  alone. On the others, write the same one.",
    wrong_server: "That is not the whole line of the server, so it does not count yet. It looks \
                   like find.example:443/ and 64 more letters and digits.",
    server_of_another: |name, at| {
        format!(
            "“{name}” is found through {at}, and this computer is not. If it uses that server too, \
             your computers can find it from other networks, and the server learns when it allows \
             access and who looks for it, and also whom this one looks for."
        )
    },
    use_server: "Use it here too",
    direct: "Look for a direct path",
    direct_note: "In case the connection goes the long way round, as in a VPN. Both computers have \
                  to have it on, and it is only looked for with those that are far or that your \
                  server finds: this one then asks a public server for its address, and tells it \
                  to the other. Without this it does neither, and if your server does not pass \
                  the stream on, there is no connection through it.",
    listen: "Address that this computer listens on",
    listen_note: "0.0.0.0 is the whole network; 127.0.0.1 is this computer alone.",
    wrong_listen: "That is not an address of this computer. The one before is still used.",
    megabits: "Megabits a second, at most",
    megabits_note: "What this computer sends. If the network carries less, it sends less.",
    wrong_megabits: "It has to be a number from 1 to 4294. The one before is still used.",
    version: "Version",
    own_version: |version| format!("You have NiquinCast {version}."),
    look_for_updates: "Say when there is a new version",
    look_for_updates_note: "Once a day, at most, GitHub is asked which is the latest. GitHub sees \
                            the address of your connection, as any page that you visit does, and \
                            that NiquinCast is used there. Nothing else is sent to it, and nothing \
                            is installed.",
    from_the_next_time: "Changes count from the next time you connect or allow access.",
    what_it_can_do: "What this computer can do",
    what_it_can_do_note: "Tries what it takes to see other computers, and to be seen.",
    try_it: "Check",
    try_it_again: "Check again",
    trying: "Checking… It takes some seconds.",
    as_client: "To see other computers",
    as_host: "To be seen",
    it_can: "Yes",
    it_cannot: "No",
    ability,
    show_details: "Show the technical details (in English)",
    log_is_in: |place| format!("Details of what happens are kept in {place}"),
};

fn not_at_login(obstacle: Obstacle) -> &'static str {
    match obstacle {
        Obstacle::NoSystemd => {
            "There is no session of systemd here, which is what would start it. You can add \
             “niquincast --allow-access” to the programs that your desktop starts."
        }
        Obstacle::NotInstalled => {
            "It takes a NiquinCast that was installed from its package, which has what is needed."
        }
        Obstacle::SilentDesktop => {
            "Your desktop does not tell systemd that it has begun, so it would never start. You \
             can add “niquincast --allow-access” to the programs that your desktop starts."
        }
        Obstacle::Forbidden => {
            "This computer does not allow it, by the will of whoever administers it. NiquinCast \
             cannot change that."
        }
        Obstacle::TurnedOff => {
            "It is turned off in the list that Windows has. Turn it on in the Task Manager, under \
             “Startup apps”."
        }
    }
}

fn ability(what: &str) -> Option<AbilityWords> {
    let (name, without) = match what {
        "show the stream in a window" => (
            "Show them in a window",
            "No other computer can be seen from here.",
        ),
        "decode HEVC" => (
            "Decompress HEVC video",
            "H.264 takes its place. Without either, only a very fast network will do.",
        ),
        "decode H.264" => (
            "Decompress H.264 video",
            "HEVC takes its place. Without either, only a very fast network will do.",
        ),
        "play sound" => (
            "Play their sound",
            "You will see them without hearing them.",
        ),
        "capture the screen" => ("Capture the screen", "Nobody can see this computer."),
        "encode HEVC" => (
            "Compress HEVC video",
            "H.264 takes its place. Without either, only a very fast network will do.",
        ),
        "encode H.264" => (
            "Compress H.264 video",
            "HEVC takes its place. Without either, only a very fast network will do.",
        ),
        "capture what is played" => (
            "Capture the sound",
            "The others will see this computer without hearing it.",
        ),
        "use the pointer and the keyboard" => (
            "Use the mouse and the keyboard",
            "The others can watch this computer, and not control it.",
        ),
        "plug in gamepads" => (
            "Plug in gamepads",
            "The others cannot play here with a gamepad.",
        ),
        _ => return None,
    };
    Some(AbilityWords { name, without })
}
