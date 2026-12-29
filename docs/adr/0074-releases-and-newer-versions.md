# 0074. Releases, and programs that say when there is a newer one

- Status: accepted
- Date: 2026-12-29
- Refines: 0071 (a tag makes a release of its installers) and 0069 (the
  interface asks somebody outside of the user's own machines)

## Context

The installers of ADR 0071 are made by hand and kept with a run of CI. Nobody
who installed one hears of the next. A program that lets others in to a machine
has to be able to say that there is a version without a fault that was found.
It is given away by a public repository, and has no server of its own.

## Decision

### A tag makes a release

- **`v<version>`, pushed by the owner**, starts `release.yml`. It goes on only
  if the version of the workspace is that one, is three numbers, and the commit
  is on `main`, where everything has passed the gates.
- **The installers are made by the job that CI has for trying a branch**,
  which is a workflow of its own now (`package.yml`), called by both. So what
  is released was installed, updated and removed on a machine that is thrown
  away, like every installer before it.
- **The release has the RPM, the MSI and `SHA256SUMS`.** It is seen once all
  three are there.
- **One job may write**, the one that publishes: `contents: write`, which is
  what a release takes. It checks nothing out and builds nothing: it has the
  files of the job before it and GitHub's own program. All else can only read.
- The checksums say that a file arrived as it was published. They say nothing
  of who published it, because they lie beside it.

### The interface asks GitHub

- **Once a day at the most**, for the latest release that is neither a draft
  nor for trying, at the public interface of GitHub and without an account.
  When it asked is kept in a file before it asks, so that neither a failure
  nor another start makes it ask again. If the file cannot be written nobody
  is asked.
- **GitHub learns** the address of the connection and that NiquinCast is used
  there, because it wants a name from whoever asks. The version that runs, the
  system and anything by which one user is told from another are not sent. A
  test holds the request to that.
- **The answer is data.** One field is read, the name of the tag. It has to be
  `v` and three numbers, to the letter, and at most 1 MiB is read at all. The
  link is put together here from those numbers. No text of the answer, and no
  link of it, is shown or opened.
- **Whom to trust to be GitHub, the system says.** Where an administrator has
  a proxy that looks into connections, theirs is trusted there as by every
  other program. What such a proxy could do is say that there is a version, and
  lead to a page of GitHub's that is not there.
- **What is said**: below the pages, on each of them, what the new version is
  called and a link. No window opens for it and no notification is sent. That
  nobody could be asked is written to the log and to no one else.

### It is on until it is turned off

What speaks against it is that a program speaks to somebody its user did not
name. What decided for it:

- Who most needs to hear of a fault that was mended does not look for a setting
  that would tell them. There is no other way for them to hear: neither the RPM
  nor the MSI comes from a source that the system looks at.
- What it gives away is less than what loading the page of the program does,
  from where they have it.
- **A first start asks nobody.** The day counts from it, so there is one to turn
  it off in before anything was sent.
- The setting says in plain words whom it asks, how often and what they see.

Only the interface asks. `cast-host` and `cast-client` do not, so a machine
that is used by the command line alone tells nobody anything.

### Nothing is installed

A program that puts another in its own place has to know that the other is
from the same hands. Today it could not: whoever could change a release could
change its checksums too. What it would take:

- **A key that is not at GitHub.** The owner signs what was released, on a
  machine of theirs, as with `minisign`, whose public half is built into the
  programs. An installer without that signature is not opened. The key needs a
  place, a copy, and a second one announced in advance for when it is lost.
- **An older version is refused**, though it was signed once, and so is one
  that is signed for another system.
- **On Windows** the MSI also needs the certificate of ADR 0071, or each update
  meets the warning. A host that runs has to end first, which cuts off who is
  connected, perhaps the very user who asked for it.
- **On Fedora** none of it is for the program to do. A repository of `dnf` with
  signed packages lets the system update it with everything else, asked for by
  its administrator. That, and not an updater, is the way there.

A record of how the installers came to be, which GitHub can sign for a run
(`attest-build-provenance`), would let anybody check that they are from this
source and workflow. It takes two rights more for the workflow. It is a good
next step for people who check by hand, and no basis for a program that
installs by itself, as it trusts the same account.

### `cast-updates` is a crate, over `ureq`

It is a question over HTTPS and three numbers, apart from the window and from
everything that streams. `ureq` 3 brings nine small crates that were not
there, uses the cryptography that is, and waits on the thread that calls it. The
window opens the link by the program that the system has for it, for which
`egui` brings the crate `webbrowser` and those that take addresses apart.

## Alternatives considered

- **Off until it is turned on**, or a question on the first start. Off, it tells
  those who least need it. A question before the user has seen the program is
  answered without being read.
- **The list of tags by `git`, or a file in the repository.** The first says
  nothing of whether the installers are there. The second is a second place to
  write the version.
- **`reqwest`.** An asynchronous client for one question a day, on `hyper`.
- **HTTP written here**, over the TLS there is. Redirects, lengths and pieces
  are where such code goes wrong.
- **The roots of Mozilla built in.** They would age with the program, and no
  connection would work where an administrator has their own.

## Consequences

- The version in `Cargo.toml` has to be raised before the tag, in a pull
  request. A tag that does not match makes a run that fails, and no release.
- No run has made a release yet. What the workflow does in its own words was
  tried on a machine; the first tag shows the rest.
- A release that is taken back is spoken of until the next day's question.
- GitHub answers 60 questions an hour from one address. Behind a router with
  many users some hear a day later.
- A proxy that is set in Windows alone, and not in the environment, is not
  used. Where nothing gets out without it, no newer version is ever told of.
- 2 MB more for `niquincast`.
