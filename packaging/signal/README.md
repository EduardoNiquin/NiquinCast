# The signaling service

`cast-signal` is the server through which a NiquinCast host and its clients
find each other when they share no network. It runs on a small Linux machine
that both can reach, such as a virtual one that is rented. It is trusted with
nothing: it carries a few words that it cannot read
([ADR 0070](../../docs/adr/0070-found-through-a-server.md)). If you want it to, it
also passes on the streams that find no other way, which it cannot read either
([ADR 0072](../../docs/adr/0072-a-relay-of-the-users-own.md)).

It needs about 20 MB of memory, no domain name, no certificate and no database.

## The ports

| Port | For | Needed |
|---|---|---|
| TCP 443 | Finding each other, and streams from networks that let no UDP out | Always |
| UDP 443 | Streams that the server passes on | With `--relay` |

Both open to the internet: in the firewall of the machine, and in that of
whoever rents it out. Networks that let little out let out 443, so another port
works for some clients and not for others. Without the UDP one streams that are
passed on go by TCP, and stand still whenever a packet is lost.

**If the machine has a web site on that port already**, give this another one.
Before the service is started, write into `/etc/cast-signal.conf`:

```bash
OPTIONS="--listen 0.0.0.0:8443"
```

and open TCP 8443 in the firewalls in the place of 443, and UDP 8443 with
`--relay`: the two always have the same number. A web server that offers HTTP/3
has UDP 443 as well. The web server stays as it is. If one of your machines is in
a network that does not let it out to that port, the way around it is a second
public address for the server: the web server listens on the first one alone, and
this on the second, with `--listen 192.0.2.10:443`.

Do not have the web server pass these connections on, as nginx can with
`ssl_preread`. To `cast-signal` they would all come from one address, that of
the web server, and what one address may have is all that keeps strangers from
taking the rest: whoever opens 16 connections and proves a made-up identity on
each would shut out your machines and everybody else.

## In a container

With podman or Docker, in the root of the repository. It listens on TCP 8443,
which needs no right, and with `--relay` on UDP 8443 too:

```bash
podman build -t localhost/cast-signal -f packaging/signal/Containerfile .
podman run -d --name cast-signal --network host --restart unless-stopped \
  --read-only --cap-drop all --security-opt no-new-privileges \
  --memory 256m --pids-limit 64 -v cast-signal:/data localhost/cast-signal
podman logs cast-signal
```

or `podman compose -f packaging/signal/compose.yaml up -d`, or the same with
`docker`. The log has the line that both machines need, as below.

- **Options** go at the end of `podman run`, or into `command` of
  `compose.yaml`, and replace what is there:
  `--listen 0.0.0.0:8443 --host 1b22… --relay 10`.
- **`--network host` stays.** Through a network of containers all connections
  may seem to come from one address, with what is said above of a web server.
- **The volume `cast-signal` is the identity of the server.** To move the
  server with its line to another machine, stop it and take both along:

  ```bash
  podman volume export cast-signal -o identity.tar
  podman save localhost/cast-signal -o cast-signal.tar
  ```

  and there, before `podman run`:

  ```bash
  podman load -i cast-signal.tar
  podman volume create cast-signal
  podman volume import cast-signal identity.tar
  ```

  `identity.tar` is a secret: whoever has it can pass for the server. Only the
  name or the address in the line changes.
- **After a restart of the machine**, podman without root starts it again only
  with `systemctl --user enable podman-restart` and `loginctl enable-linger`.

## Installing it without one

Build it on the server, or on a machine whose C library is not newer. It needs
the Rust toolchain and a C compiler, and none of the libraries of the other
programs:

```bash
cargo build --release --locked -p cast-signal
```

As root on the server, in the root of the repository:

```bash
install -m 755 target/release/cast-signal /usr/local/bin/
install -m 644 packaging/signal/cast-signal.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now cast-signal
journalctl -u cast-signal
```

The journal has a line like this, which is what both machines need:

```text
start `cast-host` and `cast-client` with: --signal <name or address of this machine>:443/3f9c…
```

## Using it

Two machines that are not paired yet pair through it, each on its own network. The
host shows a code and a second number, and says what to type at the other machine
([ADR 0085](../../docs/adr/0085-paired-from-another-network.md)):

```bash
cast-host --signal signal.example:443/3f9c… --pair
cast-client --signal signal.example:443/3f9c… --pair 4821-7730 671-283-471
```

With two that are paired already, at an address that both can use:

```bash
cast-host --signal signal.example:443/3f9c…
cast-client --signal signal.example:443/3f9c… 192.0.2.7:47800
```

The address after it is the one that the host was paired at;
`cast-client --paired` lists them. The client tries it first and the server a
second later, so the same command works on the network of the host and away from
it. In the window of `niquincast` the server has a field in *Settings*, on both
machines.

## Options

In `/etc/cast-signal.conf`, which is not there at first, and then
`systemctl restart cast-signal`:

```bash
OPTIONS="--listen 0.0.0.0:443 --host 1b22…"
```

- `--host`, once for each host, lets those alone be found, by the fingerprint
  that `cast-host` prints when it starts. It keeps others from using the server.
- `--listen` is the address and the port. If the machine has more than one address,
  name the one that both use here, or what the server passes on may leave from
  another one and not arrive.
- `--relay`, `--relay-streams` and `--relay-month` are for the next section.

## Passing streams on

Where the routers of the two let no direct path open, as in many mobile networks,
there is no stream unless the server passes it on. It does so if it is told at how
many Mbit/s, and for the hosts that are named:

```bash
OPTIONS="--host 1b22… --relay 10 --relay-month 500"
```

- `--relay 10` lets each stream have 10 Mbit/s. The host keeps to it by itself.
- `--relay-streams 4` is how many there may be at once: 4 unless you say otherwise.
- `--relay-month 500` lets 500 GB leave the server for streams in a month of the
  calendar, by the clock of Greenwich. Then streams that are passed on end, and new
  ones need a direct path, until the next month. Without it there is no limit.

**All of a stream comes in and goes out again**, and most providers count what goes
out. In an hour that is, at the most:

| `--relay` | Out in an hour | Hours in 500 GB |
|---|---|---|
| 5 | 2.3 GB | 220 |
| 10 | 4.5 GB | 110 |
| 20 | 9 GB | 55 |

A desktop on which little moves takes far less. Every stream begins by the server
and leaves it when a direct path opens; what stays behind to go back to is 17 MB in
an hour. If your provider counts both ways, or counts what else the machine does, name
a limit well below theirs.

One stream of 20 Mbit/s took about one hundredth of a core of a desktop computer,
and no memory worth naming. What decides how good it is is how far the server is from
the two: choose one between them.

The title of the client's window ends in *through the server*, in its language,
while a stream goes there. The log of the server says every ten minutes how many streams there are, and
how much it was in that time and in this month.

Host, client and server have to be of the same version. If one of them says that the
server ended the connection as it began, bring all three up to date.

## What it keeps

`/var/lib/cast-signal` has its identity and its log. **Keep a copy of the
identity**, `.local/share/niquincast/identity/`: without it the server is
another one, and both machines have to be given its new line.

The log has no address and no fingerprint of anybody. Every ten minutes in
which something happened it has four counts: hosts that are there, clients that
asked, those that a host answered, and connections it let go of. Many of the
last are normal on the internet. What was passed on is one more line, without a
name. The count of the month is in `.local/share/niquincast/relay-traffic`, in
`/data` in a container, and goes on after a restart. If the log says that the
traffic cannot be counted, hosts are found all the same, and no stream is passed on:
put right what it names, or remove that file to count from nothing, and restart the
server.

To update it, put the new program in the place of the old one and restart it.
Hosts connect again by themselves. Streams on a direct path do not notice, and those
that the server passes on stand still for a second and go on.
