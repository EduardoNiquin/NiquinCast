# 0075. Access when nobody is at the machine

- Status: accepted
- Date: 2026-12-29
- Refines: 0071 (the unit of the RPM, what it starts and how it is called, and
  what the MSI takes away), 0069 (what may start a host), 0061 (what a program
  of the user cannot reach on Windows) and 0011 (what a desktop remembers)

## Context

A user wants to turn a machine on, or have it start anew, and reach it from
somewhere else. Between the start of a machine and a desktop there are the
password of the disk, the screen to log in, and then the programs of the user.
Later the screen is locked, and the machine goes to sleep.

A program of the user reaches what the user does, from when they log in, and
that without asking anybody for more rights. The rest takes a program that
runs as the system.

## Decision: what is built

### A host that starts when its user logs in

A switch on "This computer", off until somebody turns it on.

- **What starts is `niquincast --allow-access`**, on both systems. It reads the
  settings that were made in the window, has `cast-host` start by them, and
  shows no window. There is one place where the settings are, and no copy of
  them in a unit or in the registry that would grow old. If they cannot be read
  nothing starts: those of a first start would listen on the whole network,
  and the user may have chosen otherwise.
- **On Linux the unit of the RPM is turned on and off**, by `systemctl --user`.
  There the host takes the place of `niquincast` in its process, so systemd
  watches the host itself: it starts one again that crashed, and not one that
  ended with an error or that its user stopped.
- **On Windows it is an entry in the user's own list**
  (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), which takes no
  administrator. `niquincast` is a program without a console, so none is seen.
  An update of the program leaves the entry, and uninstalling takes it away.
- **The switch shows what the system says**, asked again every three seconds
  while it is seen, and not what was pressed. The program keeps no note of its
  own.
- **Its sign is the icon of ADR 0073**, which belongs to the host and is there
  whoever started it.
- The switch starts and stops nothing now. That is the button above it.

What can be in the way is told apart, and said:

| | |
|---|---|
| No systemd of the user | What would start it is missing. The command is given, for a user to put where their desktop starts programs |
| The desktop never reaches `graphical-session.target`, as some small ones | The same: the unit would be on and never start |
| The unit is not installed | It takes the package |
| The unit is masked, or a policy has Windows pass over the user's list (`DisableCurrentUserRun`) | Whoever administers the machine does not allow it, and NiquinCast cannot change that |
| Turned off in the Task Manager | Where to turn it on. Whoever turned it off there meant it, so the entry there is read and never written |

**On a machine that somebody else administers** the program uses what is open to
every program of a user, and nothing else. It looks for no second way in when
the first is closed. What its administrator forbids stays so, and the page says
in plain words that it is their decision.

### The desktop goes on with what its user agreed to

A Linux desktop asks its user before it shows its screen. What was looked at
is the source of the portal, 1.22.2, and of that of KDE, 6.8.4:

- The host asks for an answer that holds until it is taken back, and keeps the
  token that stands for it (ADR 0011). KDE goes by it without asking if every
  screen that was chosen is there, by its identity, and for the pointer and the
  keyboard if the same devices are asked for.
- **The portal keeps the answer for one program**, by the name that it has for
  whoever asks. It takes that from the unit of systemd that the process is in,
  if that is called `app-<name>.service` or the like. A host that the window
  started from the menu is `niquincast`. One in `niquincast-host.service` had
  no name, was another program to the portal, and its user was asked once more:
  at the first login that nobody was there for.
- **So the unit is called `app-niquincast.service`.** The portal then takes
  both for one, and what was agreed to in the window counts at login.

**When it asks and nobody is there**, the host waits, for as long as it takes.
It does not listen yet, so nobody can come in, and there is no icon. The window
says that the desktop may be asking. If somebody says no, the host ends and is
not started again. It asks when

- access was never allowed from the window before,
- the screen that was chosen is not there, as one that was taken off or, with
  some, one that is turned off,
- the answer was taken back in the settings of the desktop.

So whoever turns the switch on should have allowed access from the window once,
and logged out and in once while they are there. The page says that somebody
has to answer. Windows asks nobody.

### A machine that does not go to sleep

- **While a client is connected**, the machine is kept from suspending by itself
  and its screen from turning off, because there is no picture of one that is
  off. Always, without a setting.
- **While others may come in**, only if the user wants that (`--keep-awake`).
  Then the machine alone is kept, and its screen may turn off and be locked.
- **It is let go of** when the client leaves and when the host ends. If the
  host crashes the system does so by itself, on both.
- **On Linux by the portal**, `org.freedesktop.portal.Inhibit`, which asks
  nobody. A host has the portal anyway, or it would have no screen. KDE hands
  it to its power management, which shows the user what keeps the machine
  awake. The portal of GNOME has it too.
  `systemd-logind` could be told directly, but a lock on sleep there also stops
  a user who sends the machine to sleep themselves.
- **On Windows by a power request**, `PowerSetRequest`, with a reason that
  `powercfg /requests` shows. Not `SetThreadExecutionState`, which gives none.
- **What a person does goes first**: the menu, the power button and the lid put
  the machine to sleep as ever. On a machine with Modern Standby that runs on
  its battery, Windows ends requests five minutes after it would have slept. A
  policy may have Windows not listen to requests at all, and it does not say so.
- **`cast-awake` is a layer**, because it speaks to the system. When something
  is kept is decided apart from how, and tested without either system.

## Written down: what needs more rights

None of this is built. Each is a decision of its own.

### The lock screen, and the questions for an administrator, on Windows

Both are shown on a desktop of their own, the secure one. `DuplicateOutput`
gives it to a program that runs as `LocalSystem` and to no other
([Microsoft](https://learn.microsoft.com/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgioutput1-duplicateoutput)),
and `SendInput` of a user does not reach it either.

**What it would take.** A service that starts with the machine, and a helper
that it starts as the system inside the session that is at the screen, since a
service has no desktop. The helper follows from one desktop to the other, and
captures and types there. It has to follow the session too, when a user logs
in, out, or changes. Ctrl+Alt+Delete is a call of its own (`SendSAS`), which
also a policy has to allow. The MSI would be for the whole machine, by an
administrator, and the desk, the identity and the list of clients would move to
where the system alone can write.

**Its dangers.** A fault in what reads packets from the network would no longer
give away a user but the machine. Whoever is paired could answer the questions
that exist to hold back programs of the user. And a program of the user that
could add itself to the list of clients would become the system by that way.

**If it is built:** the part that speaks to the network stays without rights, as
now. The service is small, listens to nothing but that part, and takes
nothing from it but frames asked for and input. Pairing for this takes an
administrator at the machine. Both are signed.

**Recommended**, as the first of the two that take a service, and after signing
(ADR 0071): it is what a user of Parsec misses, and an unsigned program that
runs as the system should not be asked for. As a second installer or a choice
in it, never as the way that everybody gets. Not on a machine that somebody else
administers, unless they install it.

*Less than that:* a program with `uiAccess`, signed and in `Program Files`,
types into the windows of programs with more rights. It does not reach the
secure desktop, so it helps with neither of the two. Not recommended.

### The screen to log in, on Linux

It is a session of another user, before anybody has logged in. There is no
portal that would show it to a program from outside.

**What it would take.** Taking the picture from the kernel (KMS), below every
desktop, with `CAP_SYS_ADMIN`, and typing through `uinput` as a service of the
system. Sunshine captures so. Or a login that is made for this, by the display
manager itself, as GNOME has for its own remote desktop: another protocol, and
nothing that a program from outside could use.

**Its dangers.** `CAP_SYS_ADMIN` is nearly all that root may do. Such a host sees
the screen of whoever is at the machine, whichever user that is, without a
question and without the sign that their desktop shows. Passwords of the
system are typed through it.

**Not recommended.** What helps today is to have the display manager log one
user in by itself, which is a setting of the system and nothing that NiquinCast
turns on. Then the switch above is enough. Whoever starts the machine is that
user then, so it is for a machine in a safe place, and the disk is better
encrypted. Whether a locked desktop of KDE is seen and typed into through the
portal, so that it could be locked right after that, is to be tried.

**Before either system runs**, the password of an encrypted disk is asked for by
something that nobody reaches from outside. The disk can be unlocked by the TPM
of the machine instead, which is for its owner to weigh.

### A machine that is woken by the network

A machine that sleeps, or is off, starts when its network card sees a packet
made for it, with its hardware address sixteen times over.

**What it would take.** *To send it, no right at all*: a client that has kept
the hardware address from when the host was awake sends a broadcast. *To listen
for it*, a setting in the firmware of the machine and one of the network card,
which an administrator makes: `802-3-ethernet.wake-on-lan` of NetworkManager,
or the driver's page in the Device Manager. Fast Startup of Windows gets in the
way of a machine that was shut down. Few machines do it over Wi-Fi.
*From outside*, somebody at home has to send it, as the packet passes no router:
another host there that is awake, asked through the server of ADR 0070, or a
router that can.

**Its dangers.** Small. The packet proves nothing about who sends it, so anybody
on the network can wake the machine, as they can today where it is turned on.
Who wakes it still has to be paired to come in. The host would tell its
clients its hardware address, which it does not now.

**Recommended, and first of all of this**: it takes no right, and it makes "keep
it from going to sleep" unnecessary for most. A client sends the packet when a
host at its own network does not answer, and a paired host passes one on for
another. That needs a new message, and so another version of the protocol. The
program does not change the network card. It says what to set, and where.

## Alternatives considered

- **An entry in `~/.config/autostart`** instead of the unit. It works where
  there is no systemd, and starts nothing again that crashed. It would be a
  second thing to find on, off or changed. The page gives the command instead.
- **The settings written into the unit**, as an addition to it. A copy that has
  to be written at each change, and a user who edits their own finds it gone.
- **`cast-host` reading the settings itself.** Its command line would no longer
  say all that it does.
- **The Startup folder on Windows**: as good, and a shortcut takes COM to be
  made and read.
- **The Task Scheduler on Windows.** It could start a host with the rights of an
  administrator, which is more than was asked for.
- **Telling the portal the name of the program** (`Registry.Register`), which it
  has for programs that systemd does not name. It would hold for a host from
  the command line too. It is one more call that not every desktop knows, and
  the name of the unit does the same.
- **To put the program on again that was turned off in the Task Manager.** It is
  what makes people distrust programs that start by themselves.

## Consequences

- After the start of a machine nobody can come in until somebody has logged in
  there, and on Windows not while the screen is locked. The page says so.
- Whoever turned on `niquincast-host` of an earlier build has to turn the
  switch on again. No release had it. Its own changes to that unit are lost,
  and the settings of the window take their place.
- A host that is started at login by its user's list on Windows is not started
  again when it crashes.
- What the Task Manager writes is not documented. If that changes, the switch
  may say that it is on where Windows does not start it.
- What waits for an answer of the desktop waits unseen by whoever is away: the
  client only finds that nobody answers.
- What the portal and KDE do was read, and tried with nothing but a stand-in:
  see the roadmap for what a person has to look at.
