//! What is said in English.

use cast_core::trouble::Trouble;
use cast_identity::Rights;

use crate::{Host, Stages, Stream, Words};

pub(crate) const WORDS: Words = Words {
    trouble,
    stream: Stream {
        waiting: "Connected. The other computer has not shown its screen yet: somebody may \
                  have to allow it there.",
        again: "The connection was lost. Connecting again, which may take a while.",
        way_out: "Ctrl+Alt+Shift+Q closes this window.",
        stages: Stages {
            host: "host",
            path: "path",
            queue: "queue",
            decode: "decode",
            show: "show",
            screen: "screen",
            desktop: "desktop",
        },
        sound: "sound",
        relayed: "through the server",
        direct_path: "by a direct path",
        no_path: "the other computer has direct paths turned off",
    },
    host: Host {
        nobody: "This computer can be reached. Nobody is connected.",
        connected: |name, may| match may {
            Rights::Watch => format!("{name} is watching this computer."),
            Rights::Control => format!("{name} is watching and controlling this computer."),
        },
        awake: "Others can see this computer",
        open: "Open NiquinCast",
        stop: "Stop allowing access",
    },
};

fn trouble(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Unreachable => {
            "It does not answer. See that it is on, that it allows access, and that the address is \
             its own."
        }
        Trouble::AnotherComputer => {
            "Another computer answers at its address. If it is the same one, set up anew, add it \
             again with a new code. If it is not, its address has changed, or somebody is between \
             the two."
        }
        Trouble::BadAddress => "No computer is found at that address.",
        Trouble::ServerUnreachable => {
            "It does not answer at its address, and the server that finds it elsewhere does not \
             answer either. See that this computer is on the Internet and the server is running."
        }
        Trouble::AnotherServer => {
            "It does not answer at its address, and who answers as your server is another one. \
             Copy the line that your server shows into Settings again, or, if you have it from the \
             other computer, add that one again with a new code."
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
            "The other computer does not let this one in. Allow it there, or add it again with a \
             new code."
        }
        Trouble::Busy => {
            "Another computer is connected to it, and only one can be at a time. Try again once \
             that one has closed its window."
        }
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
            "The screen of this computer cannot be shared. The check in Settings may say why."
        }
        Trouble::ScreenRefused => {
            "Your desktop asked which screen to share, and got none. Try again, and choose one."
        }
        Trouble::NoControl => {
            "Your desktop does not let this computer be controlled. If it asked you, you have to \
             say yes. You can also let them watch only."
        }
        Trouble::PortTaken => "The port that this computer listens on is taken by another program.",
        Trouble::PortKept => {
            "The system does not give out the port that this computer listens on, though perhaps \
             no program has it."
        }
        Trouble::PathOffHere => {
            "It is there, but your server does not pass the stream on, and this computer has the \
             direct path turned off, which is the only other way. Turn it on in Settings."
        }
        Trouble::PathOffThere => {
            "It is there, but your server does not pass the stream on, and the other computer has \
             the direct path turned off, which is the only other way. Turn it on there, in \
             Settings."
        }
        Trouble::NoSuchName => {
            "No computer of your server shows that number now. There is another with each code."
        }
        Trouble::RightsChanged => {
            "What this computer may do there was changed. It has to connect again for that."
        }
        Trouble::CannotListen => {
            "The address that this computer listens on is not one of its own. Change it in Settings."
        }
        Trouble::Files => "The files of NiquinCast cannot be read or written.",
        Trouble::NotInstalled => {
            "A part of NiquinCast is missing. All of its programs have to be in the same folder."
        }
        Trouble::Crashed => "The program closed all of a sudden. Try again.",
        Trouble::Other => "Something went wrong. The log has the details.",
    }
}
