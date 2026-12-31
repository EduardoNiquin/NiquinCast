# 0085. Paired from another network

- Status: accepted
- Date: 2026-12-30
- Refines: 0064 (the same pairing where the two share no address, and what a
  host without an address is called), 0070 (a client that the host does not know
  is answered while it shows a code, and what is said to the server has version
  3) and 0080 (`--signal` beside `--pair`)

## Context

Two machines had to share a network once, or a VPN, to be paired. Only then did
the server of [ADR 0070](0070-found-through-a-server.md) find one for the other.
Who sets up the computer of somebody in another town has no such moment.

A client asks the server for a host by its fingerprint, which nobody types. It
has eight digits, the code, and those say nothing about where to use them. They
must not: the server would have what lets it in.

## Decision

### A second number, which the server makes up

- **While a host shows a code it has a short name with its server**: nine
  digits, as `671-283-471`. The host asks for one with *invite* when a code is
  shown, and gives it back with *uninvite* when that is used, dead or taken back.
  Each code has another name, and a name ends with the connection of its host.
- **The server makes it up**, from the random numbers of its system. So the name
  says nothing of the code, and cannot by a mistake of the host. A host that chose
  its own could also take that of another.
- **The user types two numbers and not one that has both in it.** One number, cut
  in two by the program, would be shorter to explain. It would also be typed where
  the server has another line or none, and be sent there as a name with the code in
  it if the two programs were ever to disagree on where to cut.
- **It is as public as an address.** Whoever has it can knock, and learns the
  fingerprint that the host proves to them. What lets them in is the code.
- Letters would make it shorter. Digits are on every keyboard, and are read out
  over a telephone in any language. It has one digit more than a code, so that
  neither program takes one for the other.

### The pairing of ADR 0064, through the pipe

- The server gives the two a pipe, as it gives one to a client that the host
  knows. In it they speak TLS 1.3, each proves its identity, and then they say
  what they say on a network at home: greeting, shares, proofs, and the server of
  the host. It takes some 2 KiB of the 16 that a pipe carries, and no direct path.
- **SPAKE2 is bound to the identities that the two proved to each other** there.
  Whoever puts themselves between them has two connections with two other
  identities, and the proofs do not match, with the right code too. That is the
  one thing here that keeps the server out, and it was there already.
- The pipe is no way for a stream. The client connects anew after the pairing,
  as it does at home, through the server or at an address.
- A client that comes by the name and has not come to pair is refused. Who is
  streamed to comes by the ways of those that are known.

### What a host without an address is called

The client knows its hosts by address. One that was paired so is kept under the first
eight digits of its fingerprint, which lead nowhere by themselves. The name that its
user gives it stands before that in the interface. One that was known at an address
before keeps it, and its name, and one that is paired again at an address is known
there from then on. Of two that begin alike the one paired last is kept; the other
does not hand its name on, since such a fingerprint can be made.

### How often a name can be tried

| What | Limit |
|---|---|
| Names asked for from one address | 6 at once, then one every 10 seconds |
| Asking for one host at once | As for a client it knows: 32, and 4 from one address |
| Clients that a host pairs with at once through the server | 2, beside the 8 places of those it knows |
| Wrong codes, however they come | 3, and the code is dead |
| The time of a code and of its name | 5 minutes |

A name that is asked for too often is not looked up, and whoever asked hears after the
same three seconds what they hear of one that nobody has. They do not learn that they
were too fast, nor of a right one that it was right.

One address tries 35 names while a code is good: one chance in 28 million for each
host that shows one just then. For IPv6 that is a network of 64 bits, of which it is no
trouble to have thousands. The server keeps count in 4,096 places, though, which all
addresses share, so nobody tries more than 143,360 names in that time, whatever they
have: one chance in 7,000. What they have then is the right to guess a code of eight
digits three times. Who tries that many takes the names from everybody else meanwhile,
who can pair at an address still.

## Threat model

**A server that is not to be trusted**, or whoever has taken it over, learns that a
host shows a code, for how long, and which client was paired with it: the two
fingerprints, their addresses, and that it asks for the host from then on. It learns
nothing of the code. It can

- *guess the code*, as anybody can. It needs no name for that. It has three guesses
  in a hundred million for each code, and the user of the host sees in the log that it
  is dead;
- *stand in the middle*, which is the same: it has to have the code to prove
  anything to either. A try costs the host a guess, and the client is told that the
  code is wrong or that whoever answered does not have it;
- *name another host* to the client. That one does not have the code either. It
  has one guess for each time that the user types it, and the client keeps nobody;
- *kill the code*, or keep the two apart. It could before.

**A client that is not to be trusted**, or a stranger, who tries names has the odds
above. Who has seen the name, over a shoulder, can use up the three guesses, and the
user has to ask for another code. The same goes for the address at home.

**A host that is not to be trusted** has a name that a user types only if somebody
gave it to them, with a code. They then know a host that is not the one they mean. So
does who is given a wrong address, and no program can tell.

**Somebody on the network** sees TLS to the server, and how long it lasts. How much
is said, and when, looks like a pairing.

Tested are: that the right code pairs through the server, and that a stream then
comes about; that three wrong ones are the end of the code and of the name; that
somebody in the middle who has both numbers is paired with neither, and the client
keeps nobody; that who comes by the name to watch is refused, and is not told which
codecs there are; that a name is good for one code, and gone with it, with its time and
with the connection of its host; that a name is not looked up for who has tried too
many, and how many all addresses together can try; and that messages that are none
leave nothing behind, at the server and at the host.

## Consequences

- Two machines need nothing in common but the server, whose line is typed at both. It
  is long, since it has the fingerprint of the server in it. The client may take it
  from the host as before once the two are paired.
- Both machines and the server have to be of this version. An older server ends the
  connection of a newer host at the handshake, and the log says so.
- A computer that was let in here can be shown here without a code, by its address
  alone. One that shares no network with this one has none to type, and is paired with a
  code, though the server could find it by the fingerprint that is known.
- Left out: a server that everybody uses, which would make the line unnecessary, and
  which somebody would have to run and to trust with who asks for whom.
