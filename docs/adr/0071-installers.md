# 0071. Installers

- Status: accepted; refined by 0073 (the interface says when the firewall of
  Windows blocks a host, and has the command that helps), 0074 (a tag makes a
  release of both) and 0075 (the unit has another name and the settings of the
  window, and the MSI takes away what starts at login)
- Date: 2026-12-29
- Refines: 0054 (who puts the rule for `uinput` in its place) and 0069 (the
  three programs in one directory, and the entry of the menu)

## Context

A user copied three programs into a directory. They want to install one file,
find NiquinCast in the menu, open it and have it work, and to be able to
remove it. Fedora and Windows are what it is for.

What an installer has to know: `niquincast` looks for the other two beside
itself. A Wayland desktop finds the icon of a window by the name of an entry
in its menu. FFmpeg comes in two builds on Fedora, and what NVIDIA's driver
brings may not be asked of those who have none. The firewall of Windows knows
a program by its path. And most of what is built into the programs may be
given away only with its licence.

## Decision

### One command makes either

`cargo xtask package` builds the programs, collects the licences and makes the
installer of the system it runs on, into `target/package`. What is in an
installer is described under `packaging/`, by a spec for `rpmbuild` and by a
source for WiX; the tool only says where things are. CI runs the same command
when a run is started by hand, then installs, updates and removes what came
out, on machines that are thrown away, and keeps it with the run. Nothing is
published, and a tag does nothing yet: that is for the step about updates.

The version is that of the workspace, in `Cargo.toml`. `xtask` has it built in
as every program has, and hands it to both installers.

### Fedora: an RPM

- **The programs go to `/usr/bin`**, which is one directory, and where
  somebody at a command line finds `cast-host` too.
- **What they link, rpmbuild finds**, by the name of each library and not by
  the package that has it. The FFmpeg of Fedora and that of RPM Fusion both
  give what is asked for. The names change with the release of Fedora, so an
  RPM is for the one it was made on, and CI makes it in a container of that
  release.
- **What they load when they run is named by hand.** The window needs EGL,
  Wayland and `libxkbcommon`; the libraries of X11, PipeWire and the desktop's
  portal are recommended. NVIDIA's libraries for encoding and decoding are
  recommended if the driver of RPM Fusion is installed, which leaves them out,
  and are not spoken of otherwise.
- **The rule for `uinput`** is installed and takes effect at once. Whoever
  sits at the machine may then make up input devices, and so may the programs
  they run. That was a step for the user to take (ADR 0054); now installing is
  that step, and the README says so.
- **A unit of the user, `niquincast-host`**, starts a host with the desktop.
  It is not turned on. It is started again after a crash, and not after an
  error, because its user may have said no to the desktop and would be asked
  again and again. The window finds this host at its desk like any other.

### Windows: an MSI for one user

- **An MSI, made by WiX 5.** Windows installs, updates and removes it itself,
  and shows it in the list of programs. WiX 5 is the last version without a
  fee for some of its users. It is fixed to a version, which NuGet lets nobody
  replace.
- **For the user who opens it, without an administrator**, in
  `%LOCALAPPDATA%\Programs\NiquinCast`. It has no pages: nothing in it is for
  the user to choose. What Windows shows is a bar.
- **The path never changes**, so that what the firewall was told holds for
  every version.
- **An update takes the earlier version away first.** A build of the same
  version counts as an update. What the programs keep is in another directory,
  `%LOCALAPPDATA%\NiquinCast`, which no installer knows of; an RPM knows
  nothing of a home directory either. So the identity, the paired machines and
  the settings outlive an update, and removing the program too.
- **`vcruntime140.dll` comes along**, beside the programs, where Microsoft
  allows it to be. Every program built with its compiler needs that library
  and Windows does not bring it. The machines it was tried on had it from
  something else.
- **Icon, version and name are in each program.** The firewall asks about
  "NiquinCast host". One build script serves the three apps. It is under
  `packaging/windows/`, since it is no code of theirs.

### The firewall of Windows is left to its user

The installer adds no rule, and does not ask. A rule takes an administrator,
which the installer does without, and says that others may reach this machine,
which is for its user to say. Windows asks when a host listens for the first
time. What it does with the answer
([Microsoft](https://learn.microsoft.com/windows/security/operating-system-security/network-security/windows-firewall/rules)):

- An administrator who allows it gets a rule for that path. One who cancels
  gets rules that block it, and is not asked again.
- Someone who is no administrator gets rules that block it, whatever they
  answer. A rule that blocks wins over one that allows.

The rule, for an administrator to add, before the first start or after
removing those that block:

```powershell
New-NetFirewallRule -DisplayName NiquinCast -Direction Inbound -Action Allow `
    -Protocol UDP -Profile Private `
    -Program "$env:LOCALAPPDATA\Programs\NiquinCast\cast-host.exe"
```

It has to be run as the same user, or the path is that of another.

### Neither is signed

**Windows** says of a file from the Internet that it "protected your PC", and
goes on only by *More info* and *Run anyway*. Where Smart App Control is on it
may refuse without a way around. Each version starts anew, because without a
signature there is nobody whose good name could carry over. As of December
2026, by
[Microsoft's list](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options):

| Way | Costs | For whom |
|---|---|---|
| Azure Artifact Signing | about 10 dollars a month | individuals in the USA and Canada; organizations there, in the EU and in the UK |
| A certificate of an authority (OV) | 150 to 300 dollars a year, and a key in hardware | anyone |
| An EV certificate | from 400 dollars a year | anyone; it has had no advantage for this warning since 2024 |
| SignPath Foundation | nothing | open source projects that it accepts; it is then named as the publisher |

With any of them the warning stays at first, with the name of the publisher,
until enough people have installed it.

**Fedora**: `dnf install` takes a local file that is not signed, and says that
it skipped the check. `rpm -U` refuses it.

### An icon

An N: two computers, and the stream from one to the other. It is drawn in
`packaging/icon/niquincast.svg` by hand, with its own ground, so it looks the
same on light and on dark, and with its edges on whole pixels at a size of 16.
Linux takes the drawing itself. `draw.sh` makes the `.ico` and the `.png` of
it, which are kept in the repository, so that a build needs no ImageMagick.
The window of a stream goes by the same name to a Linux desktop as the
interface, and has its icon.

### The licences

`xtask` asks Cargo what is built into the three programs on that system and
gathers the texts that each crate carries, also for the libraries inside it,
as SDL and Opus on Windows. Each text is written once, with whose it is. A
crate that brings none is listed with its authors. On Windows the text of
FFmpeg is added, from the build that is linked. It is under the LGPL and part
of `cast-client.exe`, which asks that its user can put another FFmpeg in: the
source of everything is public, and says how it is built.

## Alternatives considered

- **`cargo-generate-rpm`, `cargo-wix`, `cargo-packager`, `cargo-about`.** One
  more tool each, to be fixed to a version and installed, for a description
  that is no shorter than those here.
- **Building the programs inside the spec**, as Fedora does its own. It takes
  every crate as a source. It would be the way into Fedora's repositories,
  where this is not going now.
- **Flatpak.** One file for every distribution, and a sandbox through which a
  host would have to reach `uinput`, NVENC and its other half.
- **MSIX.** Without a signature nobody can open one.
- **An EXE by Inno Setup or NSIS.** As good for the user. Its uninstaller is a
  program of its own, and an administrator of several machines knows how to
  hand out an MSI.
- **An MSI for the whole machine.** It could ask for the rule of the firewall
  too, as it needs an administrator for everything.
- **The C runtime inside the programs.** No library to bring along. FFmpeg
  would have to be built another way, and so would everything written in C.

## Consequences

- An RPM of 12 MB: 40 MB of programs and 0.8 MB of licences.
- A new release of Fedora needs its container named in the workflow, and an
  RPM made there.
- Two builds of one version are the same to `dnf`: `dnf reinstall` puts the
  other one in place.
- A host that runs during an update goes on as the old version until it ends,
  on Fedora. On Windows its files cannot be replaced meanwhile, and Windows
  asks to close it or to restart: access is best turned off first.
- A library that a program loads by name is not found by rpmbuild. Whoever
  adds one has to add it to the spec, and on Windows to the MSI.
- The desktop's portal remembers what screen may be shared by who asks. It may
  ask once more when a host is started another way than before, from the menu
  or by the unit.
- The MSI cannot be made or tried on Linux. What CI tries is told by
  `packaging/windows/try.ps1`; it sees no warning, no question of the firewall
  and no menu.
