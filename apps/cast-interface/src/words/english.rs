//! What the interface says in English.

use cast_core::trouble::Trouble;
use cast_identity::Rights;

use super::Words;

pub(super) const WORDS: Words = Words {
    computers: "Computers",
    this_computer: "This computer",
    settings: "Settings",

    cancel: "Cancel",
    forget: "Forget",
    yes_forget: "Yes, forget",
    no_keep: "No",
    name_if_any: "Name (optional)",
    trouble,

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
    starting: "Getting ready…",
    starting_note: "Your desktop may ask you which screen to share.",
    on: "This computer can be reached",
    on_note: "It stays so when you close this window.",
    stop: "Stop allowing it",
    stopping: "Closing access…",
    own_address: "Address of this computer",
    copy: "Copy",
    only_here: "Only this very computer reaches that address. Change it in Settings.",
    findable: "On other networks it is found through your server.",
    not_findable: "Your server does not answer, so this computer is not found from other networks. \
                   It is tried again until it does.",
    nobody_connected: "Nobody is connected.",
    connected: |name, may| match may {
        Rights::Watch => format!("{name} is watching this computer."),
        Rights::Control => format!("{name} is watching and controlling this computer."),
    },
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
    log_is_in: |place| format!("Details of what happens are kept in {place}"),
};

fn trouble(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Unreachable => {
            "It does not answer, or it is no longer the same computer. See that it is on, that it \
             allows access, and that the address is its own."
        }
        Trouble::BadAddress => "No computer is found at that address.",
        Trouble::ServerUnreachable => {
            "It does not answer at its address, and the server that finds it elsewhere does not \
             answer either. See that this computer is on the Internet and the server is running."
        }
        Trouble::AnotherServer => {
            "It does not answer at its address, and who answers as your server is another one. \
             Copy the line that your server shows into Settings again."
        }
        Trouble::NotFound => {
            "It is not found. It has to be on, allow access and have the same server in its \
             settings. If it does, it no longer knows this computer: add it again with a new code."
        }
        Trouble::NoPath => {
            "It is there, but the networks between the two let no connection through. Try from \
             another network, or with a VPN that both are in."
        }
        Trouble::Unpaired => {
            "That computer no longer knows this one. Add it again with a new code."
        }
        Trouble::Busy => "It is busy with somebody else. Try again once they are done.",
        Trouble::HostHasNoScreen => {
            "It could not show its screen. Its desktop may be waiting for somebody to allow it."
        }
        Trouble::Replaced => "You connected to it from another window, and it goes on there.",
        Trouble::NotInviting => {
            "It shows no code. Ask for a new one there: each is good for one computer and a few \
             minutes."
        }
        Trouble::WrongCode => {
            "That is not its code. Look at it again. If you typed it right, somebody may be \
             between the two computers."
        }
        Trouble::Unproven => {
            "Whoever answered is not the computer that shows the code. Somebody may be between \
             the two."
        }
        Trouble::OtherIsOlder => "The other computer has an older version. Update it there.",
        Trouble::ThisIsOlder => "This computer has an older version. Update it here.",
        Trouble::NoCommonCodec => "The two computers share no video format.",
        Trouble::Lost => "The connection was lost.",
        Trouble::NoWindow => "The window to show it could not be opened.",
        Trouble::NoScreen => {
            "The screen of this computer cannot be shared. If your desktop asked you, you have to \
             say yes."
        }
        Trouble::NoControl => {
            "Your desktop does not let this computer be controlled. If it asked you, you have to \
             say yes. You can also let them watch only."
        }
        Trouble::CannotListen => {
            "The address that this computer listens on cannot be used. Another program may have \
             it: try another port in Settings."
        }
        Trouble::Files => "The files of NiquinCast cannot be read or written.",
        Trouble::NotInstalled => {
            "A part of NiquinCast is missing. All of its programs have to be in the same folder."
        }
        Trouble::Crashed => "The program closed all of a sudden. Try again.",
        Trouble::Other => "Something went wrong. The log has the details.",
    }
}

fn ability(what: &str) -> Option<&'static str> {
    Some(match what {
        "show the stream in a window" => "Show them in a window",
        "decode HEVC" => "Decompress HEVC video",
        "decode H.264" => "Decompress H.264 video",
        "play sound" => "Play their sound",
        "capture the screen" => "Capture the screen",
        "encode HEVC" => "Compress HEVC video",
        "encode H.264" => "Compress H.264 video",
        "capture what is played" => "Capture the sound",
        "use the pointer and the keyboard" => "Use the mouse and the keyboard",
        "plug in gamepads" => "Plug in gamepads",
        _ => return None,
    })
}
