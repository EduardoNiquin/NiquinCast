//! What the interface says in English.

use cast_identity::Rights;
use cast_words::Language;

use super::{AbilityWords, Words};

pub(super) const WORDS: Words = Words {
    computers: "Computers",
    this_computer: "This computer",
    settings: "Settings",

    cancel: "Cancel",
    forget: "Forget",
    yes_forget: "Yes, forget",
    no_keep: "No",
    name_if_any: "Name (optional)",
    trouble: Language::English.words().trouble,

    no_computers: "No computers yet",
    how_to_add: "On the computer you want to see, open NiquinCast, go to “This computer” and \
                 choose “Let somebody in”. It gives you an address and a code.",
    add_a_computer: "Add a computer",
    connect: "Connect",
    full_screen: "Full screen",
    change: "Change",
    of_computer: |what, name| format!("{what}: {name}"),
    is_open: "Open in a window of its own",
    address: "Address",
    address_note: "The one that the other computer shows beside the code.",
    code: "Code",
    add: "Add",
    pairing: "Talking to the other computer…",
    wrong_address: "That is not an address. It mostly looks like 192.0.2.10.",
    wrong_code: "A code has eight digits.",
    save: "Save",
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
    paired: |name| format!("{name} can come in now, and will not need a code again."),
    code_unused: "That code is no longer good. Ask for another if you need one.",
    who_may_come_in: "Who may come in",
    nobody_may: "Nobody yet.",
    forget_client: |name| format!("Forget “{name}”?"),
    forget_client_note: "It will not get in again without a new code. If it is connected, it is \
                         cut off.",

    picture_and_sound: "Picture and sound",
    sound: "Send and play sound",
    vsync: "Wait for the display with each picture",
    vsync_note: "Without this the picture comes a little sooner, but it may tear.",
    connection: "Connection",
    server: "Server that finds your computers (optional)",
    server_note: "With one, computers that are paired find each other from any network. Write the \
                  line that cast-signal shows when it starts, the same one on both. They also ask \
                  a public server for their address.",
    wrong_server: "That is not the whole line of the server, so it does not count yet. It looks \
                   like find.example:443/ and 64 more letters and digits.",
    direct: "Look for a direct path",
    direct_note: "In case the address leads the long way round, as in a VPN. Turn it on at both \
                  computers. It asks a public server for the address of this one.",
    listen: "Address that this computer listens on",
    listen_note: "0.0.0.0 is the whole network; 127.0.0.1 is this computer alone.",
    wrong_listen: "That is not an address of this computer. The one before is still used.",
    megabits: "Megabits a second, at most",
    megabits_note: "What this computer sends. If the network carries less, it sends less.",
    wrong_megabits: "It has to be a number from 1 to 4294. The one before is still used.",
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
