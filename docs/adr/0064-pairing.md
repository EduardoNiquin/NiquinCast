# 0064. Pairing

- Status: accepted; refined by 0065 (whom the host knows is looked up for
  every direct path, and a client is hung up on by every way), 0069 (a
  code without starting the host again, and names for hosts), 0070 (whom
  the host knows is looked up for whoever asks for it through a server),
  0073 (a host that proves another identity is told apart from one that does
  not answer), 0080 (the other direction needs no code, and the server is
  handed over) and 0085 (the same through the server, where the two share no
  address)
- Date: 2026-12-28
- Refines: 0005 (how a client gets to know the identity of its host), 0008
  (a host streams to nobody it does not know), 0012 (who may watch), 0043
  (whom a host helps to a direct path), 0044 (what a proven identity is
  for, and the code it left for later), 0047 (which clients control a host)
  and 0051 (what else a host says no for, and when it does)

## Context

Host and client each prove an identity, known by its fingerprint. The user
carried the fingerprint of the host to every start of a client, 64 digits
of it, and the host looked at that of a client for control alone. Whoever
reached a host could watch its screen.

What the user wants to do is to read a few digits on one machine and type
them on the other, once. That is a weak secret: a hundred million codes are
tried in no time by whoever can try them without asking. So the exchange has
to tell whoever takes part in it nothing but whether the one code they went
by was right, and to tell whoever listens nothing at all.

## Decision

### What the user does

- `cast-host --pair` shows a code of eight digits. It is good for one client,
  for five minutes, and until it was guessed wrong three times. The client
  may watch from then on, or, with `--pair control`, control the host too.
- `cast-client --pair <code> <address>` pairs, and goes on to the stream.
  From then on `cast-client <address>` is enough, and the host needs nothing
  on its command line.
- `--paired` lists and `--forget` forgets, on either side.
- `--fingerprint` and `--allow-control` stay. They are pairing by hand, for
  one run: for scripts, for a host that is reached at another address than it
  was paired at, and for whoever would rather carry the 64 digits. A client
  named with `--allow-control` comes in without being paired, and what the
  command line says counts for as long as that host runs: also for a client
  that is paired to watch alone, or that is forgotten meanwhile. `--forget`
  is another program and cannot know of it, so it says so each time.

### The exchange

- **SPAKE2, and the confirmation of RFC 9382.** A password-authenticated key
  exchange gives both sides the same key if they began with the same code,
  and nothing to try codes against if they did not. Each then shows the other
  that it has the key. [The protocol](../protocol.md#pairing) has what is
  computed, to the byte.
- **It is about this connection.** What the two have to agree on is the code
  and both fingerprints, each as its side sees it. Somebody between the two
  proves an identity of their own to each, so the two never agree, also when
  every byte is passed on and the code was typed right.
- **The host proves nothing first.** Its share says nothing of the code, and
  its proof leaves only after that of the client was right. So whoever plays
  the client learns one bit for each guess the host counts, and one that
  leaves before its proof has learned nothing and is not counted: a
  connection that breaks costs the user no try.
- **A client learns whether it speaks to the host** from the host's proof,
  and only then remembers it. It makes one attempt for each time its user
  starts it, so whoever plays the host has one guess at the code.
- **The crate `spake2` of RustCrypto, 0.5.0-pre.0.** It is maintained, it is
  the one others build on, as magic-wormhole does, and its source is short.
  It says itself that nobody has audited it independently. Its protocol is
  the one of python-spake2, older than the RFC and with a transcript of its
  own; the values of both programs are in the tests, worked out by a third one
  (`testdata/exchange.py`) that is checked against those python-spake2
  publishes. Two things are added around it, both of the RFC: a share has to
  be a point of the prime-order group (section 7), which the crate does not
  check, and the confirmation (section 4), with HKDF and HMAC from `ring`,
  which the program has for TLS already. A code goes through no slow hash:
  there is nothing to try codes against that a slow hash would hold up.
- **A version before its release**, because 0.4 stands on version 4 of
  `curve25519-dalek`, which RUSTSEC-2026-0620 names. The two versions of
  `spake2` do not differ in what they compute. It is pinned to the letter, and
  gives way to 0.5.0.

### Where it lives

- **`cast-identity`, a crate of the foundation**, has all that is about who a
  machine is and whom it knows: the identity and its fingerprint, which leave
  the transport, the code, the exchange, the two lists and `Guests`, which
  answers for a host what a client may do. It opens no connection and knows
  no message. The transport needs the identity and the session needs the
  rest, and layers do not depend on each other.
- **`cast-session` speaks it.** `pair` is the side of the client, and `serve`
  takes the `Guests`. A client that has come to pair says so with a greeting
  without codecs. A graphical interface has the same few calls as the two
  programs: `Guests::invite`, `KnownClients` and `KnownHosts`, `quic::meet`
  and `pair`.
- **Protocol 17**, for the two new messages and three new refusals. The QUIC
  mapping stays: an old client completes the handshake, reads the version in
  the greeting, and tells its user which program to update.
- **What is said to the user of a console alone**, the code and the lists,
  goes through `cast_core::console`: to the console whatever its filter, and
  never to the log file, which is kept, and sent to others to look at.

### The lists

- `paired/clients.json` and `paired/hosts.json`, in the directory of the
  application that holds the identity too. Only the user can read them on
  Linux, or look into the directories of the lists and of the identity; on
  Windows they have the protection of the user's profile.
- Written beside the old one, flushed to the disk and renamed over it: a crash
  leaves the old list or the new one. A lock beside it makes programs that
  change it at once take turns, and each change starts from what is there. One
  that hangs with the lock is waited for ten seconds, and then the user hears
  who may hold it. A list that got its new name has changed, and is said to
  have, also when the disk could not be told to keep that name.
- Read anew for every client, so that `--forget` in one program counts in
  another that runs.
- **One that cannot be read lets nobody in.** It is not taken for an empty one,
  because the next pairing would write over it. A host does not start with it
  and says which file it is; one that runs refuses whoever comes. The client
  it streams to stays: it was let in by what could be read, and a disk that
  fails is no reason to throw it out.

### Who comes in

- **A stranger is refused after the greeting of the host**, before it has said
  a word and before anything of the desktop is opened. It learns that the host
  does not know it, and its window says how to pair. That the host runs this
  program, and which version, it learned from the greeting.
- **While the host shows a code** it has to listen to what a stranger came
  for: five seconds for each of its greeting, its share and its proof, and
  five more for it to hang up. Whoever is not let in twenty seconds after it
  came is hung up on, whatever it is doing.
- **Strangers do not take the places of those the host knows.** At most four
  of them are attended to at once, of the nine clients there may be; one more
  is let go of. Who somebody is shows only once their handshake is done, so
  before that there is room for 64, and for four of them from one address, or
  from one network of 64 bits in IPv6. A handshake has eight seconds, which a
  client 300 ms away meets also when two answers of the host in a row are
  lost: it takes six.
- **A client that is forgotten while it is streamed to**, or paired again to
  do something else, has the pointer and the keyboard for less than a second
  more, and is sent no new picture or sound. A user who takes back what they
  gave means now. It is told why, and to connect again if it still may; the
  picture that was on its way when it was forgotten may reach it.
- **Nobody stays by being slow.** The thread that streams waits for its client,
  and a client that takes a byte now and then can make it wait for hours. So
  nothing of this is left to that thread: the one that listens to the client
  ends its control, and the one that waits for clients ends the connection of
  whoever is still there three seconds after they had to leave, which frees
  the place. It is the same for a host that stops. A limit on the time of
  each message would not do: there would be another wait after it.
- **A host helps nobody to a direct path whom it does not know.** It took a
  question to a STUN server and packets to an address of the stranger's
  choice. The stranger is told at once to stay where it is. A client proves
  its identity again over the direct path, and that is the one that counts, as
  before.
- **Control needs the desktop's leave as well**, where it asks for one, as on
  Linux. If the user asked for it on
  this command line, a host without it does not start; if it is only that a
  paired client may control, the host starts, and that client watches.

## Threat model

An attacker can reach the host, listen to what passes, and stand between the
two machines and change it. They do not have the machine of the user: whoever
reads the private key of a client is that client, and whoever has the account
of the host's user has no need of any of this.

**Before a pairing**, no code is shown.

- Whoever reaches the host learns that it is one, its version, its codecs and
  its fingerprint, and that they are not known to it. They see nothing of the
  desktop, and cost the host a handshake, a thread for some seconds and a few
  messages, and some lines in its log file, which has an end: 64 MiB a day.
- From the same address as a client, as from behind the same router, they can
  take the four places there are for it before a handshake, and keep it out for
  as long as they go on. So can whoever has sixteen addresses, or networks of
  IPv6, for everybody.
- They can keep the four places for strangers, which are of no use then.

**During one**, for five minutes at the most.

- Listening gives nothing about the code, then or later: it is inside TLS, and
  what is inside gives nothing to try codes against.
- Whoever reaches the host, or stands between, has three guesses at the code:
  three chances in a hundred million. After the third the code is dead, and
  the host says so.
- So they can spoil a pairing: three wrong guesses, or four connections held
  for twenty seconds at a time, and the user has to start again. The log of the
  host says that somebody guessed.
- Whoever stands between, or answers in the place of the host, has one guess
  for each time the user starts the client. If the user is told that the code
  was wrong and it was not, somebody is there, and the message says so.
- The code is on the screen of the host. Whoever sees it, and reaches the
  host sooner than the user, is let in with what the user meant for another
  machine. The host says whom it paired with, by name and fingerprint, and
  the client of the user is refused.
- On the client the code is on the command line, where other users of that
  machine can read it while the program starts, and in the history of the
  shell. It is worth nothing once it was used.

**After one**, the code is dead.

- A client is let in for its private key alone. Whoever takes the file has
  what the client may do, until it is forgotten at the host.
- A client takes a host for its private key alone. Whoever stands between, or
  has taken its address, is refused before a word is said.
- A client that may only watch is given nothing to control the host with. One
  that may control it can do all that its user can.

## Consequences

- A host can listen on the network of a user who does not trust everybody on
  it. It still listens on the loopback address unless it is told otherwise:
  whether that changes is a step of its own.
- Everybody pairs once, also those who streamed before. An old client that
  comes to a new host is told to update.
- A host is known at the address it was paired at, as it was typed. Reached at
  another, by another name or through `cast-link`, it is paired again or named
  with `--fingerprint`.
- A new code takes a new start of the host, until there is an interface that
  can call `invite` while it runs.
- If the connection breaks between the moment the host remembers the client
  and the one its proof arrives, the host knows a client that does not know it.
  The user pairs again, which replaces what was there.
- The five minutes do not run while the machine sleeps on Linux.
- Sixteen crates more, all of RustCrypto and dalek or what they stand on. No
  licence among them is a new one.

Not chosen:

- **CPace.** The better protocol, and the one the IETF's research group chose.
  It is a draft still, and of the crates that have it one follows an early
  draft without its test vectors, one was left in 2020, and one is a few months
  old and by nobody known.
- **RFC 9382 to the letter**, written here on `curve25519-dalek`. It has test
  vectors, for P-256. It would be our own cryptography, for no more security
  than the crate gives.
- **A longer secret in the place of an exchange**, as a link or a QR code. It
  needs a way to carry it, which two computers seldom have.
- **Showing the same digits on both machines** for the user to compare. It
  needs somebody at both at once, and people say yes without looking.
- **Asking the user of the host when somebody new comes.** Nobody may be there,
  and a stranger could have the question asked as often as they like.
- **A code that stays the same**, as a password for the host. Three guesses for
  ever are none, and without a limit it is guessed.
