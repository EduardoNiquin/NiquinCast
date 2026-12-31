# NiquinCast

Low-latency screen streaming for Linux and Windows, host and client on both.

The project is in an early stage. Host and client connect over the network
with an encrypted QUIC transport, in which the client verifies the host. The
host streams the screen of a Linux desktop, encoded in HEVC or H.264 on an
NVIDIA card; with NVIDIA's own driver the screen goes from the desktop to
the encoder without leaving the card. A host on Windows streams one of its
displays, encoded in H.264 by any graphics card whose driver brings an
encoder for Media Foundation. The client decodes the stream and shows it in
a window. On Windows, and on Linux with an NVIDIA card and its own driver, it
decodes on the graphics card where the card takes the stream, and in software
elsewhere. Without a card that encodes on the host, or a codec both sides
have, the stream is sent uncompressed. What the host plays is heard at the
client, in time with the picture.

## Installing

The [releases](https://github.com/EduardoNiquin/NiquinCast/releases) have an
installer for Fedora and one for Windows, and `SHA256SUMS`, by which
`sha256sum --check --ignore-missing SHA256SUMS` says whether a file arrived as
it was published. There is none yet. Until then, and for what is not released,
`cargo xtask package` makes the one of the system it runs on, and a run of CI
that is started by hand keeps both, as `niquincast-installer-Linux` and
`-Windows`. Both have
`niquincast`, the window described [below](#the-window), and the two programs
it starts.

**Fedora 45.** Install or update, and remove:

```bash
sudo dnf install ./niquincast-*.rpm
sudo dnf remove niquincast
```

Whoever sits at the computer may then make up input devices, for the gamepads
of those who control it, and so may any program they run.

**Windows 10 and 11.** Open the `.msi`. It installs for you alone and needs no
administrator. It is not signed, so Windows says that it "protected your PC":
*More info*, then *Run anyway*. The first time you allow access, the firewall
asks about "NiquinCast host"; allow it, which takes an administrator. If you
said no, or are not one, it stays blocked until an administrator
[adds a rule](docs/adr/0071-installers.md#the-firewall-of-windows-is-left-to-its-user).
*This computer* says so then, and has a button that copies what they have to run.
To update, open the newer `.msi`; to remove it, *Settings*, *Apps*.

Before an update or removing it, turn off access and close the window: a host
that runs goes on as the old version, or keeps Windows from replacing it.
Neither touches what the programs keep: the identity of the computer, whom it
is paired with and the settings. To be rid of that too, delete
`~/.local/share/niquincast` and `~/.local/state/niquincast`, or
`%LOCALAPPDATA%\NiquinCast`.

The window says when there is a newer version, with a link to it, and installs
nothing. For that it asks GitHub once a day at the most, and for the first time
a day after you first opened it. GitHub sees the address of your connection and
that NiquinCast is used there. *Settings*, *Say when there is a new version*
turns it off ([ADR 0074](docs/adr/0074-releases-and-newer-versions.md)).

## Requirements

To build it from its source:

- [rustup](https://rustup.rs). The toolchain version is pinned in
  `rust-toolchain.toml` and installed automatically.
- The libraries of the native backends: SDL3 for the client's window and,
  on Linux, PipeWire for capturing the screen, FFmpeg for the client's
  decoders, and Opus for sound.
  - Linux: the development packages of the distribution, and `clang`:
    `sudo dnf install SDL3-devel pipewire-devel libavcodec-free-devel
    libavutil-free-devel opus-devel clang` or
    `sudo apt install libsdl3-dev libpipewire-0.3-dev libavcodec-dev
    libavutil-dev libopus-dev clang`.
  - Windows: [CMake](https://cmake.org), the C++ build tools of Visual
    Studio, [LLVM](https://llvm.org) for its `libclang`, which reads
    FFmpeg's headers, and [vcpkg](https://vcpkg.io), with `VCPKG_ROOT` set
    to where it is. The first build compiles SDL3 and Opus, which takes a
    few minutes. FFmpeg is built once, beforehand, which takes longer:
    `vcpkg install "ffmpeg[core,avcodec]:x64-windows-static-md"`.
- Nothing more for the host's encoder, nor for a screen that stays on the
  graphics card: the host loads `libnvidia-encode.so.1` and `libcuda.so.1`,
  which NVIDIA's driver brings, when it starts, and `libEGL.so.1` when it
  starts to capture. A driver that serves NVENC's interface 13.0 or later
  (570 and later) encodes; without one the host streams uncompressed, and
  captures in memory where EGL is missing. On Windows it encodes through
  Media Foundation, which the N editions lack until their Media Feature Pack
  is installed, and Windows Server until `Server-Media-Foundation` is.
- Nothing more for a Linux client that decodes on an NVIDIA card: it loads
  `libnvcuvid.so.1` and `libcuda.so.1`, which NVIDIA's driver brings, when it
  starts. Without them FFmpeg decodes, and on Fedora that is H.264 alone.
- Optional: [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny) for the
  dependency audit. The gate is skipped locally when it is missing and always
  runs in CI.

## Everyday commands

| Command | What it does |
|---|---|
| `cargo xtask ci` | Runs every quality gate, exactly as CI does |
| `cargo xtask fmt` / `arch` / `lint` / `bare` / `test` / `doc` / `deny` | Runs a single gate |
| `cargo xtask hardware` | Runs the tests that need a graphics card or PipeWire, and that disturb nobody |
| `cargo xtask hardware --help` | Lists those tests in groups, some of which run only when they are named |
| `cargo fmt --all` | Formats the code |
| `cargo xtask package` | Makes the installer of this system, in `target/package`. Takes `rpm-build`, `desktop-file-utils` and `systemd-rpm-macros` on Fedora, and [WiX](https://wixtoolset.org) on Windows: `dotnet tool install --global wix --version 5.0.2` |

Each gate writes its full output to `target/xtask/<gate>.log`; the run is
summarized in `target/xtask/report.json`. A gate that hangs is stopped, and
says which test it was in. On Linux the tests may take 8 GiB of memory. If
one goes past that, a desktop may announce that the system is low on memory
and that applications should be closed: it was the gate that ran out, and not
the machine ([ADR 0067](docs/adr/0067-gates-that-hold.md)).

## The window

```bash
cargo build --release -p cast-interface -p cast-host -p cast-client
target/release/niquincast
```

`niquincast` is one program for both sides, in Spanish or English by the
language of the system. It starts the two others, which have to be beside it.

- **This computer** says whether others may come in. "Allow access" starts a
  host that listens on the network, and "Let somebody in" shows an address and
  a code, to watch or to control. The host goes on when the window is closed,
  and is there when it is opened again. For as long as it runs, an icon beside
  the clock says so, and who is connected; it opens the window and stops the
  host. Windows hides new icons behind the arrow there. A notification says when
  somebody comes in. On Linux the desktop asks which screen to share, and does
  so again with *Choose another*. On Windows with several displays, they are on
  the same page to choose from.
- **While nobody is here**, on the same page, are two switches, both off at
  first. *Allow access when I log in* has a host start by itself then, with the
  settings that were made in the window. Allow access from the window once before,
  so that a Linux desktop has asked for the screen while you were there. Nobody
  can come in before you have logged in, nor on Windows while the screen is
  locked. *Keep it from going to sleep while others may come in* is for a machine
  that waits for you. While somebody is connected it stays awake anyway. What it
  would take to reach a locked Windows, or to wake a machine, is in
  [ADR 0075](docs/adr/0075-access-when-nobody-is-there.md).
- **Computers** has those that this one can show. "Add a computer" asks for
  the address and the code; from then on one press connects. While a computer is
  shown, it says by which way and how late the picture is. *Change* has what it is
  called, and what it may do at this computer: two that were paired need no
  second code for the other direction. Choose it there, and at the other
  computer *See it from here*, on the page *This computer*.
- **Settings** has the server that finds your computers from other networks, the
  address to listen on, the direct path, the sound, how frames wait for the
  display, the most megabits a second, and whether to ask for newer versions.
  What changes for a host that runs
  counts once it is started again, for which there is a button. "Try it" says
  what this computer can do.

UDP port 47800 has to be allowed through the firewall of the computer that is
shown. Windows may refuse that port to every program, for a range that Hyper-V or
WSL keeps: the interface offers another one then, and `--listen` takes one. All that follows is the same on the command line, and says more of how
it works.

## Trying it

Start the host. It streams to clients it knows, so the first time have it show
a code for one:

```bash
cargo run --release -p cast-host -- --pair control
```

On Linux the host streams the screen. The first time, the desktop asks which
screen to share; the answer is remembered, and `cast-host displays --choose`
has it ask again. On Windows it streams the main display, and nobody is asked;
`cast-host displays` lists the others, by the names that `--display` takes. It
does not start while the desktop is locked.
Just to try the connection, it can stream a moving test pattern instead:

```bash
cargo run --release -p cast-host -- --test-pattern --pair
```

Connect a client, giving it that code:

```bash
cargo run --release -p cast-client -- --pair 4821-7730 127.0.0.1:47800
```

The code is good for one client, for five minutes and for three tries. The two
now know each other, and from then on neither needs it:

```bash
cargo run --release -p cast-host
cargo run --release -p cast-client -- 127.0.0.1:47800
```

`--paired` lists whom a host lets in, and which hosts a client knows.
`--forget` takes one of them out: at the host by the first digits of its
fingerprint, or by the name you gave it with `--name` beside `--pair`; at the
client by the address. A client that is forgotten while it watches is cut off
within a second or so. A host you started with `--allow-control` for that
client goes on letting it in until you stop that host. If a client says that
the code is wrong and you typed it right, somebody may be between the two
machines.

A client that was paired with `--pair` alone only watches. Pair it again to
change that. One that was paired with `--pair control` controls the host: its
user points, clicks, scrolls and types in the window as if they sat at the
host. Keys are told by their place on the keyboard, so the layout that counts
is the host's. The first time, a Linux desktop asks its user for the pointer
and the keyboard too, and remembers the answer. One that was asked for the
pointer alone, by an earlier version, asks again. Windows, from Windows 10,
version 1703, asks nobody. It takes nothing from the client for the windows of
programs with more rights than the host, unless the host is started as an
administrator, and never for the questions for an administrator and the lock
screen; the host says so once in its log.

Without pairing, both sides print their fingerprint when they start: `cast-host
--allow-control <client fingerprint>` lets that client in while it runs, to
watch and control, and `cast-client --fingerprint <host fingerprint>
<address>` takes that host and no other.

Either program says what the machine it is on can do, without the other one:

```bash
cargo run --release -p cast-host -- check
cargo run --release -p cast-client -- check
```

For each thing it needs, such as capturing the screen or decoding HEVC, it
tries what it was built with and says in a line which works and is used, and
why another does not. The user is asked nothing, no window is seen and no
sound is heard. What a desktop asks its user for, the screen and the pointer
of a Linux host, it says is offered, not that the user will agree. A report of
a problem best starts with these lines, which are in the log file too.
`check --json` writes them to the output for a program to read.

The client hears what the host plays, whichever output that goes to. The host
goes on playing it too. Mute its output to hear it at the client alone: what
is captured is the sound before the volume of the output. Some Windows
machines, those with Intel's Smart Sound driver among them, are said to
capture silence then. A Windows host needs version 1703 of Windows 10 or later
for its sound. A host that cannot capture sound and a client without an output
go on without it and say so; a Windows host tries again until it can.
`--no-sound` turns it off, on either side. Give it to one of them
when both run on one machine: the client would play into what the host
captures, again and again.

The pointer in the window follows the hand at once, and looks as that of the
host does: the picture comes without it on a desktop that can leave it out,
as KDE and Windows can, and is drawn with it on any other. A client that only watches
sees the pointer of the host in the picture, beside its own.

The gamepads of that client's machine are plugged into a Linux host too, four
at the most, while it controls it: games there see each as one of the Xbox 360,
and have it rumble in the hands of the user. They rest while the window has
not got the focus. For that the user of the host needs the right to make up
devices, `/dev/uinput`. The RPM gives it, and so does Steam. Without it the
host says so when it starts, and goes on without gamepads; this rule gives it
to whoever sits at the machine, and with it the programs they run may type as
a keyboard could:

```bash
sudo cp packaging/linux/60-niquincast-uinput.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger /dev/uinput
```

A game that takes the mouse to turn its view gets it: the window holds the
mouse for as long as the game does, and gives the pointer back where the game
shows it again. To leave a game that goes on, use Alt+Tab in a window; in
full screen, press Ctrl+Alt+Shift+F first. This too needs a desktop that can
leave the pointer out of the picture.

When it starts, the host says which codecs the hardware of the machine
encodes, and where the desktop puts the screen it shares: `place=Card {…}`,
or `place=Card` on Windows, when it stays on the graphics card,
`place=Memory` when it comes through memory; a warning says why where the card could have been used and was not.
`--through-memory` takes it through memory in any case, for a card or a
desktop that shows it wrong on the way over the card.
The client says which codecs it decodes, with the first picture whether it
decodes on the graphics card or on the processor, and on Linux why not on the
card. A stream that the card gives up on goes on on the processor, with a
warning, where that decodes its codec. On Linux, with
`CUDA_VISIBLE_DEVICES=-1` in its environment, the client leaves an NVIDIA card
alone and decodes on the processor, for a card that shows the stream wrong. The stream uses the first of the host's codecs that the client
has. `--bitrate` sets the most megabits
per second an encoded stream may take, 20 by default. The host asks its
encoder for less when the connection carries less, so that on a slow link
the picture gets coarser instead of late, down to a floor below which it
skips frames instead.

The client shows the stream in a window. Once a second each side says how
its stream is going, in one line: frames per second, bitrate, frames skipped
and lost, and how long a frame takes, stage by stage. The client also says
it in the title of its window:

```text
NiquinCast · 60 fps · 12.3 Mbit/s · 23 ms (host 5 + path 1 + queue 0 + decode 1 + show 8 + screen 8 + desktop 0) · sound 41 ms
```

Its window speaks Spanish on a system that does, there and where it says why there
is no picture; the log is in English.

The window takes the size of the stream when the first frame arrives, or the
largest of its shape that the display has room for. With Ctrl, Alt and Shift
held, four keys are the client's own, and no other key reaches the host:

| Keys | |
|---|---|
| Ctrl+Alt+Shift+F | Full screen, or back to the window. `--full-screen` starts in it |
| Ctrl+Alt+Shift+S | Shows that line over the picture, or hides it. `--report` starts with it |
| Ctrl+Alt+Shift+D | The next display of a Windows host with several, for a client that controls it |
| Ctrl+Alt+Shift+Q | Closes the client |

In full screen, a client that controls its host also takes the keys that its
system keeps for itself, such as Alt+Tab, Alt+F4 and the Windows key, and
sends them to the host: the way out is Ctrl+Alt+Shift+F.

In that line, `host` is the time from the capture of a frame until its host sent it, with
its capture and encoding. The time on the way is in two parts: `path`, what
the way takes at its fastest, half the shortest round trip to the host; and
`queue`, what the frame took beyond that, waiting behind other data, or
waiting for a frame before it that the network delayed or lost. A frame that
loses a few of its packets is rebuilt from the others without waiting; one
that loses more is asked for again, a round trip later. `decode` is the time until its picture was
ready and `show` the time until the window had it, with the wait for the
display: the window shows a frame at a refresh of the display, so that the
picture is never torn, and `--no-vsync` shows each one at once, sooner but
where the screen may tear. Where the system says when the display
refreshes, as Windows and the desktops of Wayland do, the window is handed the
newest frame just before each refresh, and `show` holds the wait for that
moment. `screen` is the time from there until the display refreshed next, and
`desktop` that of the whole refreshes after it before the frame was seen: a
window beside others waits one there while the desktop puts the screen
together, and one in full screen may wait none. On X11 the system does not
say, and the caption has neither. `sound` is how old the sound is when the system is handed it, which
takes some more time to play it; the client's line in the log says it beside
the other (`sound_ms`, `latency_ms`), with how many pieces of 10 ms a second
were guessed because they had not come (`sound_guessed`). The host's own line splits
its part into capture, encoding and sending, says how many keyframes it
sent a second, how many frames that let a client that lacked some go on
without one (`recoveries`), and how large its largest frame was
(`keyframes`, `largest_kb`), and says what the encoder was asked for (`asked_mbit`,
`asked_fps`) and what the connection was found to carry (`carried_mbit`,
once it has found a limit). It also says how many pictures its screen had each
second (`screen_fps`), and what became of those it did not send: more than the
host asks for (`beyond_rate`), replaced by a newer one while the host was busy
(`missed`), or left out for the connection (`skipped_for_connection`),
because the client decodes no more (`skipped_for_client`) or while an encoder
that failed is about to be tried again (`skipped_for_encoder`). `repeated` counts
pictures sent again, and `encode_max_ms` is the slowest frame to encode. When the link cannot carry
every frame even so, the host skips some instead of falling behind; the
client does the same with frames that arrive faster than it can show them,
and leaves frames out when its decoder falls more than 100 ms behind. Both
count as skipped; frames that never arrive count as lost. A client whose
decoder is why it fell behind tells its host how many frames a second it
decodes, and asks for more again once its decoder has room for them. The
host sends it no more than that, leaves the others out, and
says in its line how many it was asked for (`client_fps`).

A stream has as many frames a second as the display of the client refreshes,
if the screen of the host has as many. More than 60 it has only while they take
no more than three quarters of the bitrate, so that the picture is no coarser
for them: a game in heavy motion on a fast display may need more than the
default `--bitrate` for it. `asked_fps` says how many the encoder was told of.

Each program also writes everything it logs, and the same numbers as one
metric a line, to a file a day that programs can read (JSON lines):

| System | Directory |
|---|---|
| Linux | `~/.local/state/niquincast/logs` |
| Windows | `%LOCALAPPDATA%\NiquinCast\data\logs` |

`CAST_LOG` and `CAST_LOG_FILE` set what goes to the console and to the file,
as in `CAST_LOG=debug`. The console leaves the metrics out unless it is
asked for them: `CAST_LOG=info` shows them. A program writes at most 64 MiB a
day to the file, and says in its last line that it is full.

Each program asks the system for socket buffers that hold a keyframe that
arrives at once, and says when it starts what it asked for and what it got.
Linux grants no more than `net.core.rmem_max` and `net.core.wmem_max`, which
are 208 KiB before Linux 6.18; the program then warns, and a keyframe may
lose packets on its way in. To raise the limits until the next restart:

```bash
sudo sysctl -w net.core.rmem_max=1572864 net.core.wmem_max=743424
```

and to keep them, put the same two settings, as `net.core.rmem_max =
1572864` and `net.core.wmem_max = 743424`, in a file of `/etc/sysctl.d/`.
When a client's connection ends, or a host stops, a program on Linux says
how many datagrams its socket dropped for want of room. Windows counts them for the whole machine
only: `netstat -s -p udp` shows them as "Receive Errors".

Stop either program with Ctrl-C, or the client by closing its window. It
closes the connection, so the other one sees the stream end at once; a
second Ctrl-C ends the program without waiting for that. On a machine
without a display, `--no-window` makes the client count the frames instead
of showing them, and play nothing.

To connect from another machine, start the host with
`--listen 0.0.0.0:47800`, allow UDP port 47800 through its firewall, and give
the client the host's network address. The host lets in nobody it was not
paired with, and logs each client it serves. `--help` lists the other options.

A host streams to one client at a time. Another one says why there is no
stream, in its window until you close it and in its log: the host is busy, it
does not know the client, it has no screen to show, or the two programs are of different versions, and
which one to update. With `--no-window` it ends at once. So it does with `--no-explaining`, for a program that started it and
tells the user itself, by the exit code
([ADR 0069](docs/adr/0069-an-interface.md)). A client that crashed can be
started again at once: it takes its place back from its own old connection.

A client whose connection is lost connects again by itself, for up to five
minutes, by the same ways as at first. Its window stays, with the last picture,
and says so. Close it to end the stream. If you open another window meanwhile,
that one keeps the stream, and the first one stops. After a refusal, or once the
host has stopped, the client does not try again, unless what it may do was
changed there: then it is back at once, with that
([ADR 0076](docs/adr/0076-streams-that-go-on.md)).

If that address leads the long way round, as one of a VPN may, the two look for
a path between the public addresses of both machines, through the routers of
both and without opening a port in either, and go over to it if it is the faster
one. Each asks a public STUN server for its own address then. They do so only
when the way by the address takes 10 ms there and back or more, or is through a
server of yours (below), so in one house nobody is asked. The title of the window
says which way the stream goes, and so does the interface at either machine.
`--no-direct`, or the switch in *Settings*, turns that off, at one machine for
both; the other says so where a path might have helped. When that path stops
working, the picture stands still for a moment and goes
on by the address you gave; the two look for a direct path again and take it
once there is one.

Two machines that share no network at all find each other through a small server
of yours, `cast-signal`, on a machine that both can reach. Start both programs with
what the server prints when it starts. If they are not paired yet, the host shows a
second number, which stands for its address:

```bash
cast-host --signal signal.example:443/<fingerprint of the server> --pair control
cast-client --signal signal.example:443/<fingerprint of the server> \
  --pair 4821-7730 671-283-471
```

In the interface the server goes into *Settings* at both, and the second number into
the field for the address. The server learns nothing of the code and cannot pair in
the place of either. From then on `cast-client --paired` says what the host is called.
Two that were paired at an address are found so too:

```bash
cast-host --signal signal.example:443/<fingerprint of the server>
cast-client --signal signal.example:443/<fingerprint of the server> 192.0.2.7:47800
```

A host that was started with a server when it was paired has told the client of
it. Both `cast-client` and the interface look for that host through it from then
on, without `--signal`, and for no other host. In *Settings* the interface offers
it for the computer itself. The address is the one that the host was paired at. If it does not answer there
within a second, the client looks for it through the server as well, and goes by
whichever is there first: so the same command works at home and away. Through the
server the two connect through their routers, without an open port in either.
The server carries what they need for that and cannot read it, sees
nothing of the stream, and is not needed once it has begun. Where the routers let
nothing through, the client says so. With `--no-direct` at either machine they ask
nobody for an address and tell each other none, so there is no such connection,
and the client says that this is why.

Started with `--relay`, the server passes the stream on in that case, encrypted
between the two as ever, by UDP or, from networks that let out nothing but the web, by
TCP. The stream then begins by the server at once and goes over to a direct path if one
opens, or stays with the server if either machine has `--no-direct`. The title of the window says *through the server* for as long as it does. All
of that is traffic of the server, for which there are limits. How to set it up, and
what it costs, is in [packaging/signal](packaging/signal/README.md).

To try a stream over a link worse than the network, put `cast-link` between
the two. It carries what they send each way at a chosen rate, delays it, and
loses some of what the host sends, always at the same places, which
`--in-bursts-of` makes come several in a row, and `--scatter-losses`
moves from one period to the next so that they do not fall on the same
datagram of every frame. `--lose-one-in-to-host` loses
some of what the client sends too. `--jitter` adds up to that many
milliseconds more to each datagram's delay, the same every run, and
`--reorder` lets one overtake another. With the host on its default address,
on the same machine as the link:

```bash
cargo run --release -p cast-link -- --listen 0.0.0.0:30000 --host 127.0.0.1:47800 \
    --rate 20 --delay 20 --jitter 10 --lose-one-in 50 --lose-one-in-to-host 100
```

The client connects to the link's address instead of the host's, with the
host's fingerprint: `cast-client <link machine>:30000 --fingerprint
<fingerprint>`. Allow UDP port 30000 through the firewall of the machine of
the link. Once a second the link says what it forwarded each way, what it
lost each way, and what its queue dropped (`--queue`, 128 KB each way by default),
and when it stops, all of it. It serves one client, the last it heard
from, and asks nobody who they are. The host does, as without the link.

Two things that look like problems and are not:

- On Windows, a link with a small packet size (a VPN, for instance) makes the
  QUIC library log `sendmsg error ... 10040` warnings while it probes for
  larger packets. The stream is not affected.
- Some machines reserve ranges of UDP ports, and binding the default one
  fails with "address already in use" although nothing uses it. Choose
  another with `--listen`; the window offers one with a button.

## Documentation

- [Roadmap](docs/roadmap.md): what is done and what comes next.
- [Architecture](docs/architecture.md): pipeline, crates and dependency rules.
- [Protocol](docs/protocol.md): the messages and how they travel over QUIC.
- [Conventions](docs/conventions.md): code, testing, logging and Git standards.
- [Decision records](docs/adr/): why things are the way they are.

## License

[MIT](LICENSE). The libraries it is built with have licences of their own;
[deny.toml](deny.toml) lists those that are allowed. The letters of the
interface are Noto Sans, under the
[SIL Open Font License](apps/cast-interface/fonts/OFL.txt).
