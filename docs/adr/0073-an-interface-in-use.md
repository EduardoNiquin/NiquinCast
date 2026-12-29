# 0073. An interface in use

- Status: accepted; refined by 0080 (a port that the system keeps is told from
  one that is taken)
- Date: 2026-12-29
- Refines: 0069 (a tray icon belongs to the host, one window for a user, words
  that more than one program says, and more troubles), 0070 (the address and
  the server are tried together), 0071 (what can be known of the firewall of
  Windows, and said), 0051 and 0064 (a host that proves another identity is
  told apart from one that does not answer)

## Context

The first interface was used by hand and does what it should. What it lacks
came out by using it: the server of ADR 0070 could only be named on a command
line, the window of a stream spoke English to everybody, a host that could not
listen or was behind a firewall said nothing that helps, a setting changed
while a host ran did nothing, and with the window closed nothing on the screen
said that others may come in. The last is the one that matters most: nobody
should be watched without a sign of it that they can see.

## Decision

### The address first, and the server a second later

A client that knows an address and a server tries the address, and after one
second, or as soon as the address has failed, the server beside it. The first
that connects is used, and the other is given up. Nobody has to say which way
is taken, so a computer that was paired by its address is found from anywhere.

- **The address first**, because at home it answers in some milliseconds. The
  server then learns nothing, and no public STUN server is asked.
- **Not one after the other.** An address of another network often does not
  refuse; it stays silent until the time for a connection is over.
- **Giving one up costs the host nothing.** Its one place is claimed with the
  greeting, and only the way that is used gets as far.

When both fail, it is the failure of the server that is told: that the address
does not answer is what the user expects away from home. The server that does
not answer, one that proves another identity, a host that is not there or does
not know this client, and no path between the two are troubles of their own.
The third is one sentence because the server does not tell the two apart, on
purpose. One failure at the address goes before "not there": that
another computer answers at it.

The interface has one field for the line that `cast-signal` prints. It is
checked while it is typed, and counts for hosts and clients alike.

### A crate for what several programs say

`cast-words` has the sentences for each trouble, for the window of a stream
and for who is connected, in Spanish and English, and asks the system for its
language. The interface keeps the words that only it says. The window of a
stream draws letters of Latin-1 alone, and a test holds its words to them.
What `check` finds is said as what the user can or cannot do; the names of
libraries and their reasons, in English, come with a box to tick. Logs,
errors and command lines stay English.

### A port that is taken is changed by a button

The default stays 47800. Windows takes blocks of a hundred ports or so out of
the range it gives to programs, normally from 49152 on, for Hyper-V and
others, on each machine others. No fixed port is safe from that, 47800 is
below the normal range already, and another default would break the address
that each computer was paired at. So a host that cannot have its port says so,
and a button starts it on another, which is kept in the settings: the first
that is free of a short list, spread between 17800 and 28800, or else one that
the system picks. The page says that whoever connects by the address has to
add the computer again.

### The firewall is read, and never changed

While a host is to be reached and nobody is connected, the interface reads the
rules for `cast-host.exe` from the registry and which kinds of network are in
force from the firewall itself. By the documentation neither takes an
administrator. If
everything that is in force blocks, it says so, and has a command to copy that
takes away the rules of this program that block and adds one that allows. An
administrator has to run it. NiquinCast changes no rule.

What it cannot know: another firewall, a rule for all programs, or one that an
organization sets elsewhere. It then says nothing, because a warning that is
wrong sends the user to look for what is not there.

### Settings count from the next start, which is a button

A host says at its desk by which orders it runs. Where they are not those of
the settings, the interface says so and offers to start it again, and that
this cuts off who is connected. To change a host while it runs would need a
way for each setting through the listener, the encoder and the sound. All of
them are set seldom.

### The icon is the host's

`cast-host` shows the icon from when it listens until it ends. So it is there
whoever started the host, on a command line and by the systemd unit too, and
whichever window is closed; and it cannot be there without a host or the other
way round. It says whether anybody is connected and who, looks different then,
opens the window and stops the host. ADR 0069 had it as a visitor of the desk.
That would be a program more, to be started, kept alive and installed, and
when it crashed a host would go on unseen.

- **Who comes is announced**, by a notification that goes when they leave.
  Windows hides a new icon behind an arrow, and few look at an icon all day.
- **Where the desktop shows no icon**, as GNOME without an extension, the
  notification stays until it is closed. It comes again when the icon is taken
  away while somebody is connected. The interface says that there is no icon.
- **`cast-tray` is a layer** of its own, because it speaks to the system.
  `StatusNotifierItem` and its menu are some 600 lines over `zbus`, in the
  version that the host has already for the portal. The notification area is
  Win32. Neither adds a dependency from outside to the host.
- **The picture is drawn** in the size that is asked for, from the three
  shapes of the icon, so that no decoder of images is needed. A test compares
  it with the icon that is installed.

### One window

The icon and the menu of the desktop both start `niquincast`. The second one
finds a lock that the first has, leaves a call beside the desk and ends. The
first comes to the front. A Wayland desktop lets no window do so by itself, so
there it is marked in the task bar.

## Alternatives considered

- **The server first, or both at once.** The server would learn of every
  connection at home too, for a second that is saved away from home.
- **Another default port**, or a different one on each machine. See above; and
  one that differs has to be told to everybody who opens a router.
- **To ask for an administrator and add the rule.** It is one question more
  that a user learns to answer with yes, and ADR 0071 left it to them.
- **`ksni`.** Its licence, the Unlicense, is not among those of `deny.toml`.
- **`tray-icon`.** It brings GTK and libappindicator on Linux.
- **The icon in the interface**, which would stay without its window. It takes
  140 MB, and a host that was started otherwise would have none.

## Consequences

- An icon and a notification are as good as the desktop that shows them. With
  neither, as where no session bus is reached, a host streams all the same and
  says so in its log and at its desk. It is the user who started it.
- Whoever runs programs as the user can hide the icon. They could read the
  private key too.
- Two hosts on one machine have two icons, though the interface shows the
  first.
- A notification has the name of the client in it, and some desktops keep
  notifications.
- What was seen on Windows is only what CI runs: the window behind the icon,
  without a taskbar that a person looks at.
