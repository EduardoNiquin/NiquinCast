# 0044. A client proves who it is

- Status: accepted; refined by 0047 (the clients that control a host), 0051
  (the session tells clients apart by their fingerprint), 0064 (the code it
  left for later, and who may watch), 0065 (one client proves the same
  identity on every connection of its stream) and 0070 (it proves it to the
  server it finds its host through, too)
- Date: 2026-12-24
- Refines: 0005 (what a client proves), 0008 (what a listener asks of a
  client it does not know) and 0012 (what has to come before input)

## Context

A host proves its identity to its clients and learned nothing of theirs.
[ADR 0005](0005-host-identity.md) and
[ADR 0012](0012-first-audit.md) forbid a host to take input from a client
it has not authenticated: whoever can type on a machine owns it. Pairing
was planned for M5.

On 2026-12-24 the user asked to control the host from the client, starting
with the pointer, and moved a first form of client authentication up to
come before it.

## Decision

- **A client proves an identity the way a host does.** It has a self-signed
  certificate and a private key of its own, made on first run, and is known
  by the SHA-256 fingerprint of the certificate. TLS asks it for the
  certificate and for a signature with the key. There is nothing new to
  trust, to build or to explain: the two ends do the same.
- **Every client proves one.** One that does not is turned away in the
  handshake. A client without an identity would be a second kind of client,
  which every later decision would have to think of.
- **A machine has one identity**, whether it is a host or a client at the
  time, kept where the host already kept it. The user has one fingerprint
  to carry for each machine.
- **The transport says who a client is, and the program decides what it may
  do.** `QuicListener::accept` returns the fingerprint with the connection.
  The transport lets any identity in, and the session never hears of
  identities: a program that lets a client control its machine will hand
  the pipeline of that client the means to, and the pipeline of any other
  client none.
- **Over a direct path a client proves its identity again.** The one that
  counts is the one of the connection that is used.
- The QUIC mapping becomes version 4 (`niquincast/4`), so that a client of
  before is told of another version instead of a refused certificate.

Not chosen:

- **A password or a code typed on the client.** It is what a user expects
  in the end, and it needs more: a limit on guesses, and a way for one that
  watches the exchange to learn nothing. It would hand over a fingerprint,
  so it can come on top of this. It stays in M5.
- **Refusing to stream to a client that is not known.** It would close the
  other half of what [ADR 0012](0012-first-audit.md) left open. The user
  asked for control; who may watch stays as it was, for M5.

## Consequences

- The program can tell one client from another, and a client that comes
  back is known again. The host logs the fingerprint of each client it
  serves, and a client logs its own.
- Whoever reaches a host can still watch its screen.
- A client that is refused learns of it just after its handshake, because
  in TLS 1.3 a client is done before its host has seen what it proves.
- The private key of a client is worth as much as the control of the hosts
  that trust it. On Linux its owner alone can read it; on Windows it has
  the protection of the user's profile, as a host's there.
