# 0070. Found through a server

- Status: accepted; refined by 0072 (the server passes a stream on where its user
  wants that, and what is said to it has version 2), 0073 (the address is
  tried first, and the server beside it a second later) , 0080 (a host
  hands its server over when it is paired) and 0085 (two that do not know each
  other are paired through it, and what is said to it has version 3)
- Date: 2026-12-29
- Refines: 0005 and 0044 (the same identities are proved to a server, and to
  each other through it), 0008 (what a stranger on the internet can have of a
  server and of a host), 0043 (a path that opens without a first connection),
  0064 (a host decides whom it answers there too) and 0065 (a connection that
  has a path and no first connection)

## Context

A client reached its host at an address that both could use already, as one of
a VPN, and `--direct` then found a shorter way. The user wants what Parsec
gives: two machines that are paired find each other from any network, with
nothing in common but the internet.

What was missing is somebody that both can reach, who says to each that the
other is there. A direct path needs little more: each side has to hear at
which addresses the internet sees the other, up to four times, and to begin at
about the same moment.

Whoever does that is on the open internet, and is asked by anybody. It would
be a poor place to keep anything worth taking.

## Decision

### A server of the user's, `cast-signal`

- One small program that the user runs on a machine that both can reach. A
  host started with `--signal` stays connected to it. A client started with
  `--signal` asks it for the host by the fingerprint it was paired with.
- If the host knows the client, the server carries a *pipe* between the two:
  16 KiB each way, for 40 seconds at the most. They open a direct path with
  what they say in there, and need the server no more.

### It carries words that it cannot read

- **Through the pipe the two speak TLS 1.3 with each other**, with the
  identities they have, as they do on any connection. Inside, they say word for
  word what a client and its host say over a first connection (ADR 0043,
  ADR 0065): the addresses of two ends each, and another try. The checks of
  both begin when they have heard each other, as before.
- So a server that lies has nothing to lie about. It cannot make up an address,
  nor change one, nor read one. It can say that somebody asks who does not, and
  they then fail to prove who they are. The host sends no packet to anybody
  before they have.
- The QUIC connection over the path proves both identities once more, and the
  host looks up once more whether it knows the client.
- Signing each address was the other way. It would have been new cryptography
  of our own, with replays to think of, and the server would have read the
  addresses.

### The host decides, and the server is told nothing

- **The host tells the server nothing of whom it knows.** The server passes
  every question on, with the fingerprint that the client proved, and the host
  answers those of clients it knows. To the others it says nothing, nor does
  it tell the server that it does not.
- **Whoever is not answered hears the same after the same three seconds**:
  that the host is not there, or does not know them. It is so if the host is
  not there, if it does not know them, and if it was asked too often. So a
  stranger does not learn that a host is there, not even one who knows its
  fingerprint.
- The user of a client that is paired waits those three seconds too when the
  host is off, and reads both reasons.
- A list of clients at the server would have saved the host the questions. It
  would have been a list of who may enter where, in the place that is easiest
  to take, and one that `--forget` would have to reach.

### TLS over TCP, on port 443

- **TCP, because it is let out.** A network that lets out no UDP cannot open a
  direct path either, but one that lets out calls and stops QUIC on port 443 is
  common, as companies do to see what they can of the web. The path begins with
  the checks of a call, and has a chance there. A server that was reached by
  QUIC would have been the weaker part.
- **No HTTP and no WebSocket in it.** The two ends prove who they are with
  certificates of their own, which nothing that ends TLS on the way could pass
  on, and HTTP would be a parser more that strangers can write to.
- **Beside a web site it has another port, or another address.** A web server
  that has port 443 could pass the connections on unopened, by the name
  `niquincast-signal/1` that a client says in ALPN. All would then come from
  its own address and share what one address may have, and a stranger with 16
  identities made up on the spot would shut everybody out. It takes the PROXY
  protocol to tell them apart, which says where a connection came from and may
  be believed from the web server alone. That is in the roadmap.
- **The server has an identity as the others have**, and is known by its
  fingerprint: a small server may have no domain name, and no authority would
  vouch for it. It prints what the user copies to both machines once,
  `name:port/fingerprint`. There is no way to leave the fingerprint out. Little
  would be lost without it, since the server is trusted with nothing, but
  whoever stood on the way could learn all that the server does.
- One crate more, `tokio-rustls`, by the authors of rustls. It is what `quinn`
  does for QUIC.

### It holds up against strangers

| What | Limit |
|---|---|
| Connections | 512, and 16 from one address. In IPv6 a network of 64 bits is one address |
| Connections begun from one address | 20 at once, then one every 3 seconds |
| To prove an identity, and then to say why one came | 8 seconds each |
| Asking for one host at once | 32 clients, 4 from one address |
| What a pipe carries | 16 KiB each way, and 40 seconds from the question on |
| What a host says | 400 messages at once, then 20 a second |
| Silence of a host | 30 seconds; it says every 10 that it is there |
| Somebody that takes nothing | 10 seconds |

- **What is beyond a limit is let go of before it costs anything**, and
  nothing waits in a queue without an end. The paces of addresses are kept in
  a table of 4,096, which never grows: some addresses share a place there, and
  nobody outside can know which.
- **Whoever does not name the protocol is let go of**, in the handshake or right
  after it. Over TCP, rustls lets in a client that names none. The host does the
  same in the pipe.
- **It amplifies nothing.** An address that only claims to be somebody's gets
  no further than the handshake of TCP, and the server speaks no UDP.
- **A stranger has neither it nor a host send a packet to anybody else.** The
  server connects to nobody. A host sends checks only where a client that it
  is paired with told it to, and to no address of a private network. A client
  that is paired could do that before.
- **It writes down no address and no fingerprint**, at any level of its log.
  Every ten minutes in which something happened it counts: hosts that are
  there, clients that asked, those that were answered, and connections it let
  go of.
- With `--host` it lets only the hosts be found that its user names. Others
  then have no use for it.

Measured on 2026-12-29 on the loopback interface: 354,000 connections in 20
seconds from 200 addresses, each with a handshake that never went on, took 6.6
seconds of one processor. The server held 22 MB of memory at the most, 12 more
than when nobody came.

A connection that proves an identity costs 1.7 ms of one core of a
desktop computer, measured over 18,000 of them in 16 seconds from 1,000 addresses,
and nothing that stays: 19 MB of memory at the most, and 21 with 512 at once that
ask for a host and wait. With 500 hosts connected it held 18 MB, and a flood
of 40,000 more, of which 1,800 were let in, took no host's place. Nearly all of
the time goes into the key exchange and the signatures, on the curve P-384.

The key exchange is on X25519 since, and P-384 is no longer there to be chosen: what
the server spends on such a handshake went from 1.59 ms to 1.05, measured apart from
everything else over 3,000 of them, three times each. The rest is the signatures.
The numbers here are those from before.

So what a flood costs has a limit, and it is not low. The table of paces lets in
some 1,400 connections a second at the most, after the first ones, whoever comes
from wherever: that is more than two such cores. About 1,800 addresses that
go on at their pace keep one busy, and fewer do with the smaller one of a
rented machine. For as long as it lasts, hosts are then found late or not at all,
which was not tried, and streams go on.

### What happens in the middle

- **The server restarts.** A host connects again after a second, and then
  after twice as long each time, up to a minute. It says once in its log that
  it is not found, and once that it is again.
- **A host loses its connection and comes back.** Its newer connection takes
  the place of the older one at once, since it proved the same identity.
- **A stream has begun.** It does not notice what becomes of the server.
- **No path opens.** The client says that the host was found, that no way
  between the two opened and why, and that an address that both can use, as one
  of a VPN, needs none.

### Where it lives

- `cast-rendezvous`, a layer: the messages, the server, and the side of a host
  and that of a client. It gives each end of a pipe as a stream of bytes.
- `cast-transport` connects over such a stream, whoever carries it:
  `connect_introduced` and `QuicListener::introducer`. A client that comes so
  waits with the listener like any other, and the session does not know by
  which way it came.
- `cast-session` joins the two, for hosts with `be_found` and for clients with
  `find`. The programs have an option each, and an interface can call the same.
- How an identity is proved over TLS moved to `cast-identity`, since two layers
  need it.
- `cast-signal` is an app of two options. A unit for systemd and how to install
  it are in `packaging/signal/`.

## Threat model

**A server that is taken over**, or whose user is curious, learns

- which machines connect, by fingerprint, from which address and when;
- which client asks for which host, and whether it is answered, which is
  whether the two are paired. It can ask in the name of any fingerprint it has
  seen, and learn that too;
- how much the two say to each other and when, and not what.

It can keep them apart, or answer none. It cannot watch, control or pair, nor
pass for either. A host that it lies to looks up eight clients at a time, however
many the server names, how often it names them and whatever it says is over: a
place is taken until the lookup has ended. Of those that the host knows it
spends a handshake on four at a time, for five seconds each, and while it does
others may not get in, which the server could have seen to anyway.

**A client that is paired** is met once at a time, from when it has proved who it
is, and so leaves the other places to others.

**Somebody on the way to the server** learns that a machine speaks TLS with it,
and how much. The certificates of both are encrypted.

**A stranger**

- learns that a server is there, and its fingerprint, and nothing of any host;
- who knows the fingerprint of a host can have it look up a file, and can keep
  its clients from being heard. The places of a host are 32, a question that is
  not answered holds one for three seconds, and one address may ask once in
  three seconds. So eight addresses take all places for some 15 seconds, with
  what each may begin at once, and a quarter of them after that. To keep all of
  them takes about 32 addresses;
- who has 32 addresses can also take every connection of the server, and keep
  new ones out for as long as they go on. Hosts that are connected stay, and
  streams go on;
- who has about 1,800 addresses can keep a fast core of the server busy with
  proofs of identity, as measured above, and with fewer a slow one;
- finds many addresses easily in IPv6, where one is a network of 64 bits and one
  customer of a provider often has 256 of those or more. A server listens on
  IPv4 alone unless it is told otherwise;
- who has the address of a client, as from behind the same router, can use up
  what that address may have.

## Consequences

- Two machines that are paired need no VPN and no open port, if their routers
  allow a direct path. The user needs a machine on the internet with one TCP
  port open.
- The two have to be paired first, over an address that both can use.
- Such a connection has one way. When the path dies the stream ends after five
  seconds, and the user connects again. A path that is looked for again through
  the server is in the roadmap.
- Two machines behind one router may not find each other so: the router would
  have to send back what is meant for its own public address, and addresses
  inside a network are not taken from a peer. There the address inside does.
- A network that only lets its users out through a web proxy, or that opens
  their TLS to look inside, keeps them from the server. In the second case the
  client says that somebody is between.
- Two hosts with one identity, as one machine that is started twice, take the
  server's attention from each other, once a minute.
- Each side still asks a public STUN server where it is seen (ADR 0043).
- If the server loses its identity, both machines have to be given the new one.
- A **relay** has its place: when no path opens the two have a pipe already, in
  which they trust each other. It needs a pipe that lasts, has room for a stream
  and is not for everybody, which this one is not on purpose.

Left out:

- **A limit for wider networks of IPv6**, as one for all of a customer's. How
  wide that is differs between providers, and nobody has to listen on IPv6.
- **Pairing through the server.** The exchange of ADR 0064 would keep its
  strength: the pipe leads to whoever proves an identity, the server in the
  middle would be one more that has a guess for each try, and three wrong ones
  end the code. What is missing is not there but before it. A client that was
  given eight digits does not know whom to ask for. Either the user carries the
  fingerprint of the host too, or the host has the server know it by something
  short. That has to be unlike the code, or the server would learn some of it,
  and a stranger could try short names until a host that is pairing answers.
  And a host that is pairing has to answer strangers, which it never does here.
- **Accounts, or a password for the server.** They would keep strangers from
  using it, which `--host` does, and be one more secret.
- **Several servers for one host**, until somebody has two.
