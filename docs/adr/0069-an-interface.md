# 0069. An interface

- Status: accepted; refined by 0071 (installers, and an icon), 0073 (the
  tray icon is the host's, one window, and words shared by the programs), 0074
  (it asks GitHub for newer versions), 0075 (a host that starts at login),
  0079 (the display is chosen there) and 0080 (it says how a stream goes)
- Date: 2026-12-29
- Refines: 0051 (who says why there is no stream), 0064 (a code without
  starting the host again, and names for hosts) and 0066 (what a machine can
  do, for a program to read)

## Context

Everything was done on a command line, on both sides. A user wants one
program that shows the computers they know, lets them be in one with a click,
and says on the other side whether that computer can be reached and by whom.

Four things had to be decided: what draws the window, whether a stream runs in
the same process, how the programs talk to each other, and what is told to a
user who does not read logs.

What the toolkit has to do: Linux with Wayland and Windows from one code base,
a licence that goes with MIT, a fast start and a small size beside FFmpeg and
SDL, keyboard and screen readers, few dependencies that pass `deny.toml`, and
tests without a display.

## Decision

### The toolkit is egui, by way of eframe

It is MIT or Apache, draws with OpenGL through what the system has, and needs
no package to build or to link. It tells screen readers what it shows, through
AccessKit, on both systems. Its test harness presses buttons by the names that
a screen reader reads, without a display. It has no look of a system, which a
program with one look on two systems does not need.

- eframe is built without its default features: OpenGL and not `wgpu`, which
  would bring a compiler of shaders and more than double what is built.
- The letters are Noto Sans, regular and semibold, inside the program: the
  same on both systems, and with the letters of most languages in Latin,
  Greek and Cyrillic script. They are under the SIL Open Font License, whose
  text is beside them.
- winit does not say on Linux whether the desktop is dark. The crate
  `dark-light` asks the desktop's settings, and the registry on Windows.

### A stream runs in a program of its own

The interface starts `cast-client` and `cast-host`, which have to be in its
own directory. It never loads FFmpeg, SDL or a driver for video.

- A driver that crashes takes the stream along, and the interface says so.
- SDL and winit both want the first thread of their process. Each has one.
- A host goes on when the interface is closed: it is nobody's window.
- What the command line can do and what the interface can do is the same
  code. `cast-local` has the orders that one gives and the others take, and
  the tests of the two programs read them.

Pairing alone runs in the interface: it is a connection and two lists, and the
code is not on a command line, where other users could read it.

### They meet at a desk

A host that runs keeps a *desk*: a directory beside the identity of the
machine, which its user alone can look into. The host holds a lock there for
as long as it runs, writes what a user wants to see of it into one file, and
takes away the files in which something is asked of it: a code, the end of a
code, or to stop. It looks ten times a second, the interface four times.

- **Other users of the machine** cannot start a stream, read a code or end
  one, because they cannot open the directory. It has the protection that the
  private key has, and who gets past that needs no code. On Windows both have
  that of the profile of the user.
- **A host that crashed** is not taken for one that runs. The system lets go
  of the lock, whatever became of the host.
- **An interface that is started later** finds the host that runs, also one
  that was started on the command line. A second host streams without a desk,
  and warns.
- The code is on the disk while it is good, five minutes at the most. The file
  is written anew without it when it is used, and is gone when the host ends.
  A host that crashes leaves it behind, good for nothing: a code is only known
  to the process that made it up.

### A program says by its exit code what went wrong

`cast_core::trouble` lists what a user can do something about, or has to know:
the other computer does not answer, it is busy, the code is wrong. Each has an
exit code from 40 on. The programs still log every cause in English. The
interface has a sentence for each trouble in each language, and says beside
the computer or the switch it is about. Any other end is a crash. A client
that the interface started does not explain itself in its window
(`--no-explaining`).

`check --json` writes what `check` found to the output. The interface has both
programs do it, so that trying a driver cannot crash it either.

### What the interface decides is apart from what it draws

`model` says what is shown when, over a `Machine` that is pretended in tests.
`screens` draws it with egui. `words` has a structure with a field for each
thing that is said, filled once for each language: one that lacks something
does not compile. The tests draw every page in both languages, light and dark,
into pictures in `target/interface/`, with a painter of their own that needs
no graphics card.

### Smaller choices

- The interface has the host listen on the network, `0.0.0.0:47800`, and
  `cast-host` still on this machine alone: here the user has pressed a button
  that says that others may come in.
- A host has a name that its user can change. The list of an earlier version
  is read as it is. An earlier version refuses a list with names in it.
- A new invitation lets watch, unless the user chooses more.
- To forget a computer or a client takes two presses, and a stream one.

## Alternatives considered

- **Slint.** Its licences are the GPL, a commercial one, and one without a
  price that asks for its mark in the program or on its page. Whoever takes
  this program under MIT would have to keep to one of them.
- **GTK 4.** At home on one of the two systems. On Windows it brings a tree
  of libraries larger than all of this program, under the LGPL.
- **iced.** Its licence is as good. What was found of it telling screen
  readers what it shows was in forks, and in no release of its own.
- **A web view.** Another engine on each system, and a package to install on
  Linux.
- **egui on the SDL window there is.** One library less. It would need its own
  glue for input, clipboard and screen readers, the last with unsafe code.
- **The stream in the same process.** A crash in a driver would close the
  interface, and closing the interface would end the host.
- **A socket on the loopback address with a secret in a file.** The secret has
  the same protection as the desk, and there would be a port and a protocol
  too.
- **A Unix socket and a named pipe.** Two pieces of platform code. The pipe
  can be read by everyone unless it is told otherwise, in unsafe code.
- **A pipe to the child.** An interface that was closed could not come back
  to the host it had started.

## Consequences

- `niquincast` is 18 MB without its symbols, 1.2 MB of them letters, and uses
  about 140 MB of memory when a processor draws for it. That is more than was
  hoped for beside `cast-host` (11 MB with symbols).
- Some 200 crates are built for it on Linux, many of which the workspace had.
  Two versions of `zbus` are among them, never both in one program.
- `deny.toml` has five new exceptions. Two are for the Boost licence, of the
  clipboard on Windows. Three are for crates that `zbus` 6 took in and that
  are therefore called unmaintained: AccessKit still uses version 5. They have
  to go when egui moves on.
- A Windows machine without a driver for OpenGL cannot open the window. The
  command line still works there.
- Names in scripts that Noto Sans has no letters for, such as Chinese, are
  shown as boxes.
- The window looks at files four times a second while it is open, also when
  nothing happens.
- A computer that does not answer and one that proves another identity are one
  trouble to the user, because the transport tells them apart in words alone.
- **A tray icon** would be one more visitor of the desk. It needs nothing of
  the host.
- **Unattended access** needs a host that a service starts. It would keep the
  same desk, if it runs as the user. One that runs as the system, to show the
  lock screen of Windows, would need a desk with other rights, which is for
  that step to decide.
- An installer has to put the three programs into one directory.
