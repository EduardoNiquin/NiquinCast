# 0080. Less to do by hand

- Status: accepted; refined by 0091 (a first connection that takes long is
  measured for less than a second)
- Date: 2026-12-29
- Refines: 0043 and 0065 (a direct path is looked for unless somebody turned
  that off, once the stream has begun), 0069 (the interface says how a stream
  goes), 0064 (who was paired in one direction needs no code for the other, and
  is told of the server), 0070 (its address is typed at one machine alone),
  0072 (what the desk of a host says of a relay), 0073 (a port that the
  system keeps is told from one that is taken) and 0076 (what a client that
  connects again looks for and says, and that it does so when its rights were
  changed)

## Context

What two machines need from their users was all there, and some of it had to be
known. The direct path took a stream from 150 ms to 20, and only if both had
been told `--direct`. Who forgot one of the two got 150, and nothing that said
why.

## Decision

**A direct path is looked for unless somebody turned that off**

It was off for two reasons: it asks a public STUN server, and it cost some
seconds before the first picture where no path opened. Neither is as it was:

- **The stream begins at once**, by the first connection, and goes over when a
  path is there. The search is the one of 0065 for a path that died, begun
  without a wait. A path that is never found costs nothing that is seen.
- **Nobody is asked anything where it is of no use.** A client whose first
  connection takes less than 10 ms there and back looks for no path: the two
  are in one house, or as good as, and less than a frame is to be gained. So in
  a network at home no server hears of either. It is the least of what comes in
  a second that counts, each time before it would look: right after a handshake
  a machine is busy, and one late answer said of two programs on one machine
  that they were far from each other.
- **A host asks only when a client it knows has asked it** (0064). A stranger
  cannot have it look for anything.

What remains: with a computer far away, each side asks a STUN server for its
public address, and tells it to the other. The server learns that this address
runs something that uses STUN, as with a call in a browser. The other side is
paired, and has mostly that address already. That is little beside 130 ms on
every motion of the hand, and it is said where the switch is.

**It is turned off at either machine**, for both: in *Settings*, or by
`--no-direct`, which takes the place of `--direct`. Who has it off does not name
`niquincast/6+direct`, as before, asks no STUN server and tells the other no
address.

A file of settings from before says `"direct": false` for everybody who never
touched the switch. The setting has another name now, so that they have it on.
Who had turned it off on purpose loses that with the new name, and has to turn it
off once more: the file does not tell the two apart. That is accepted. It was off
for all but those who had looked for it, and it is said here so that it is known
when somebody asks.

**Off is off through a server too** (0070, 0072). The addresses that a search is
about go to a public STUN server and to the other machine, and not to the server
of the user, which reads nothing of what it carries. So a server is no reason to
ask for them against the wish of either user:

- A server that passes streams on keeps the stream, for as long as it lasts, and
  that is traffic of its user. Both sides say so in their logs, and the one that
  would have looked says it to its user as above.
- Through one that does not, no connection can be made. The client says that this
  is why, and which of the two machines has it off: *no way between the networks
  opened*, as it says otherwise, would have its user look for the fault where it
  is not. A host tells it by one more word in the pipe, *off*. The switch says so
  before anybody turns it.

**A client that connects again looks anew** (0076), as at the first time: where
the network has changed, so has the path. It does by the same options, and the
host by its own, so who has it off at either machine has it off then too. The
search of the connection before ends with that connection, at both ends.

**The side that has it on says when the other has it off**

The names in the handshake say so to both. It is worth a word only where a path
would have helped: the stream goes by the address, and takes 10 ms or more. The
client then says it in the title of its window, and the interface of either
machine under the stream, with where it is turned on.

**The interface says how a stream goes**

- By the address, by a direct path or through the server, and what the network
  takes there and back at the host, or how late the picture is at the client.
  Each is what that side knows. In words, for whoever wonders why it feels slow
  today; the numbers for whoever looks into it are in the report, as before.
- **A host says it at its desk** (0069), in place of whether it is relayed. The
  time there and back is never twice the same, and each change is a file
  written. So it is said anew when it has changed by more than a fifth and 3 ms.
- **A client says it on its output**, one line of JSON a second, if it is told
  to by `--tell`, as the interface does. The interface has started it, so there
  is a pipe already and no desk is needed, which would have to be found, locked
  and cleaned up for each. Its log goes to the other output.
- A client goes on when the interface is closed. It writes on a thread of its
  own, drops what is not read, and stops writing when nobody can read any more.
- **While the connection is lost** (0076) there is no way and no lateness to
  speak of. The client says so once, and at each attempt that fails, and the page
  says that the connection is made again in the place of what was true before. A
  host knows of nobody then: its desk names no client, once it has noticed, and
  the way of the new connection when that is there.

**A computer that is paired in one direction is paired in the other without a
code**

A pairing (0064) proves to both sides which identity the other has, over a code
that a person carried. The host kept what the client may do, and the client the
address of the host. For the other direction all that is missing is those two
things, which are for a person to say at each machine and no secret. So nothing
is sent for it, and there is no message:

- At the computer that is to be seen, *Change* beside the other one has *what it
  may do at this computer*: nothing, watch, or watch and control. It is the
  same list as *Who may come in*, and what is chosen counts at once.
- At the computer that is to see, *See it from here* beside a client asks for
  its address and no code. A host does not know where its clients would be
  reached: they came from behind a router, by a path or through a server. An
  address at which another computer is known already is refused, with the name of
  that one: it would take its place, and the identity that was pinned there. Only
  a new code does that, which proves who is there.
- **Both users have to want it**, since each does one half at their own machine.
  Either half alone lets nobody in: a host that did not allow it refuses the
  client, which says so and where to allow it.
- Control needs the leave of the desktop on Linux, which a host asks for when a
  code is made. It is asked for at the same moment here, by a word at the desk
  (`AllowControl`), and once for all that wait for it: a code may do so too, and
  each is answered. The other computer may do more only when the desktop has said
  yes. If the answer is no, the page says so, and it may do what it could before.
- **What it may do is changed for a stream that runs too**, and that ends it: the
  parts of a host are made for one or the other. The page says so before it is
  saved, if that computer is connected. The other one is told that its rights have
  changed, by a reason of its own (*Rights changed*, protocol 19): *you connected
  from another window*, which it was told first, is not what happened. It connects
  again by itself, as after a connection that was lost (0076), and the host looks
  up anew what it may do. One that may do nothing any more is told that it is not
  known, and that ends it.
- What the user leaves as it was in *Change* is not written. The form may stand
  open while another program lets that computer in or shuts it out.

On the command line there is nothing new: `--allow-control` and `--fingerprint`
take the fingerprints that both programs print.

**The server is handed over with the pairing**

The line of a server has a name, a port and 64 digits, and had to be carried to
every machine. Now a host that was told of a server tells it to whoever pairs
with it, in one more message after its proof (`Server of the host`, protocol
19). It goes to nobody else, over a connection whose other end has just shown
that it has the code.

- **It is kept with that host, and used to reach that one alone.** What a
  computer knows of a host is its address, its identity, its name and now its
  server. The computer that was let in gets no server of its own by that: its own
  host is not found through one, at login neither, and nobody else is asked for
  there. Taken as the one setting, as it was at first, the word of one host had
  decided where its guest is found and where it asks for all its others.
- **The guest has it for itself if its user says so.** Under the empty field in
  *Settings* it says which computer is found through which server, and what that
  server would learn, with a button. It stands there for as long as there is
  something to offer, so nothing is to be seen once and is gone.
- **`cast-client` does the same**: it looks for a host through the server that the
  host named. `--signal` goes before it, and a host that is named by
  `--fingerprint` has said nothing.
- A host that has another server later is not found by those it told of the one
  before. They are paired again, as with a host that has another identity.
- **Who hears what.** The server of A, handed to B, learns the identity and the
  address of B, and that B asks for A, each time that B connects and A does not
  answer at its address within a second. That is what A has it for. It learns
  nothing of the other hosts of B, nor whether B lets anybody in, until the user
  of B presses the button: then also when B can be reached, who asks for it, and
  whom it asks for of those that named no server. The card of each computer says
  through which server it is looked for, and that this one learns of it.
- What this trusts: a host that was let choose where its clients ask for it. It
  cannot have another play the host, whose identity is pinned. What it says is
  shown to a person, so its name holds letters, digits, `-`, `.` and `_` or is an
  address, and anything else is no server: no character that moves a cursor or
  turns the reading round.
- Only the host tells. A client that has a server and pairs with a host that has
  none could tell as well, but a host that is found through a server because
  somebody was let in to watch is a step that its user should take.

**A Windows host says what is wrong, and goes on**

- **A port that nobody has.** Windows keeps ranges of ports, for Hyper-V, WSL
  and others, and refuses them as *not allowed*, while `netstat` shows nobody.
  That was told together with a port that another program has. It is a trouble of
  its own now, whose words do not send anybody looking for a program that is
  not there. For either the interface offers another port, as before, and the
  error of `cast-host` names `--listen` and, for this one, the command of
  Windows that lists the ranges. The same refusal comes from a port that a
  program shares with nobody, so the words say *perhaps*.
- **A click into the console.** Who clicks into a console of Windows begins to
  select text, and everything that is written there is held up meanwhile. A host
  stopped at its next line in the log. A client that controls the machine could
  do that with one click, and could not take it back: its stream had stopped. A
  host turns the selecting by the mouse off for as long as it runs, and puts it
  back however it ends by itself: when it is over, at a second Ctrl+C, and when it
  is stopped while it still starts, where it ends at once. For that it watches for
  Ctrl+C from before it changes the console, and what a program has to put back is
  kept in one place (`cast_core::undo`), which also a process that stops at once
  goes through. One that crashes or is ended from outside puts nothing back. Text
  is selected from the menu of the console still. Windows Terminal does not hold a
  program up, and is not changed by it.
- **A second computer that finds the host busy** is told that one at a time can
  be connected, that another one is, and what has to happen. The words were
  about *somebody else*, who is most often its own user at another machine.

## Alternatives

- **On in the interface and off on the command line.** The two would be tried
  against each other with one side off, which is what went wrong.
- **To ask the user the first time.** The question is about addresses and
  routers, and whoever does not know the answer is whom this is for.
- **To wait for the path before the first picture**, as before. It saves the
  move, which costs a keyframe, and takes up to five seconds.
- **To ask the other machine for the other direction**, over the connection of a
  stream. It would save one of the two steps, for a question that pops up at a
  machine where perhaps nobody is, sent by one that may only have been let watch.
- **Both directions with every pairing.** Whoever lets a guest watch has not
  asked to see the machine of the guest, nor has the guest offered it.
- **To write the log of a host on a thread of its own**, so that a console that
  stands still stops nothing. It would lose lines, or keep them without an end,
  in every console, for what one system does with one click.
- **To choose another port without asking.** The others know this computer by its
  address and port, and would not find it any more.
- **To look for a path always.** In one house it finds one no better than what
  there is, and a server hears of every stream.

## What was not tried

Nothing here ran between two machines, over the internet or on Windows. The two
programs streamed a test pattern to each other on one machine: what each says of
the stream, also while its host is gone and once it is back, the server that is
handed over at a pairing, a client whose reader goes away, and the two errors of a
port. The mode of the console was compiled
for Windows and not run there.

By hand:

1. With both machines on networks that are far from each other, and no option
   given: the first picture is there as soon as without a path, and some seconds
   later the title of the window and the page of either machine say *by a direct
   path*, with the time there and back going down.
2. *Look for a direct path* off in the settings of one, and its host started
   again: the other says that the first has it off.
3. On *Computers*, *Change* beside the other computer, *Watch and control*,
   *Save*: on Linux the desktop asks, if a host runs. At the other computer, *See
   it from here* on *This computer*, its address: it is shown, without a code.
   The same once more from *Watch only* to *Watch and control* while the other
   computer is connected: the page says that saving ends its connection, it goes on
   until the desktop is answered. Then the other window says that its rights have
   changed, and is back a moment later with the control.
4. A computer without a server is paired with a host that has one: its card says
   through which server it is looked for, *Settings* has an empty field and offers
   that server, and from another network *Connect* finds the host.
5. On Windows, `cast-host` in a console that is not Windows Terminal, and a click
   into it from the client: the stream goes on. After the host has ended, the
   mouse selects text there again: after one Ctrl+C, after two in a row with a
   client connected, and after one right after it was started.
6. On Windows, a host on a port that `netsh interface ipv4 show
   excludedportrange protocol=udp` lists: the page says that the system does not
   give it out, and *Use another port* works.
7. A second computer connects while one is connected: it is told that only one
   can be at a time.
