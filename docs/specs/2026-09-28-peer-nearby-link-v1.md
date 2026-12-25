# Linking nearby computers

Status: selected. The [enrollment](2026-09-27-peer-enrollment-v1.md),
[enrollment host](2026-09-27-peer-enrollment-host-v1.md) and
[network](2026-09-27-peer-network-v1.md) contracts still apply; this document
records only what changes.

## Why

Linking two computers took a name, a typed `persist`, an invitation copied
between machines by hand, a prepare step, a send step, an approval and three
separate grants. Nobody does that twice. Two computers on the same network can
find each other, so the only thing the user should have to do is say which
computer to link and check that both screens show the same code, the way
Bluetooth pairing works.

## Turning linking on

`Request::Enable {}` turns linking on with defaults. It changes nothing when an
authority is already active. Otherwise it creates the authority the user would
have chosen: a persistent store on a Resident host and a session authority on a
Portable host, named after the computer. The settings page sends it when it
opens and linking is off or the links would end with qol, so opening Linked
devices is the local request the enrollment contract requires. Residency itself
is never changed.

An active session authority on a Resident host is the one case `Enable` changes:
it is persisted in place, keeping its identity, links and grants. This covers
residency that arrived after linking was turned on, for example through profile
sync. It is skipped when a store directory already exists.

A computer that keeps no links says so before linking, on every way of linking.

## Discovery

The advertisement adds two claims: `name`, the authority name cut to 200 bytes
on a character boundary, and `link`, the enrollment listener port. The
enrollment listener therefore binds before discovery starts. Both are claims,
not trust: a name shown before the codes match is only what the other computer
says about itself.

The supervisor keeps at most 16 nearby computers: discovered peers that are not
linked, not revoked and not this computer, with at most eight endpoints each.
Service removal and discovery failure drop them. The network snapshot exposes
them as `nearby`. A rename is advertised the next time networking starts.

A linked computer is not listed as nearby. Its new request to link is listed.

## The exchange

The computer where the user clicks Link is the joiner. It connects to the
other computer's enrollment listener with ALPN `qol-nearby/1`, pinning the
discovered peer ID; the listener proves its key and learns the joiner's key
from the same TLS handshake. It dials every address advertised for that
computer at once and takes the first that completes TLS against the peer ID.

1. Joiner sends `offer`: a SHA-256 commitment to a random 32-byte nonce, its
   name and its storage lifetime.
2. Inviter creates an ordinary invitation bound to the joiner's key and name,
   with the connection's local address as its only endpoint, and answers with
   the invitation document and its own random nonce, or a rejection.
3. Joiner reveals its nonce. The inviter checks it against the commitment.
4. Inviter records the code on the invitation and answers `bound`.

The code is the first four bytes of SHA-256 over a domain label, the inviter's
key, the joiner's key and both nonces, as a big-endian integer modulo one
million, shown as `123 456`. The commitment stops a machine in the middle from
choosing its nonce after seeing the other one, so it cannot grind two
connections into showing the same code.

## Confirming

Linking is one click on the joiner and one confirmation on the inviter. Both
computers show the code. Only the inviter shows a confirming Link button; the
user checks there that its code matches the joiner's.

- The click on the joiner is its consent. Once the code arrives, the joiner's
  host prepares an ordinary outbound join from the received invitation and
  redeems it over `qol-link/1` while its page keeps listing. A stale pending
  join for the same computer is abandoned first, because clicking Link again is
  an explicit local decision.
- When both users click Link at once, the computer with the smaller peer ID is
  the joiner and the other one confirms.
- The inviter's confirmation approves at once if the redemption has arrived.
  Otherwise it is remembered on the invitation and the redemption is approved
  the moment it arrives.
- A nearby invitation accepts a redemption only from the key and name it was
  bound to, and only after the code exists.
- Declining cancels the invitation on the inviter, or drops the offer on the
  joiner. The invitation's 120-second expiry bounds the whole exchange.

The inviter's confirmation carries the grants the user left ticked: the
operations that computer exposes to peers, offered per plugin. The inviter
stores them with the new link in the same commit. The settings page grants
nothing on the joiner's click; either computer can allow operations afterwards
from the linked device. Nothing is granted that the user did not see ticked, and
the grant checks against the installed catalog are unchanged.

## A link only one side holds

A computer that lost the link, by a lost reply, an abandoned join, an unlink
while the other was away or a new session identity, must be able to get it back
or have it removed.

- Linking again: a request from a key the inviter already holds is offered like
  any other, and confirming it replaces that link's name and grants. A completed
  link drops the other open nearby offers toward the same key.
- Dropping it: a normal session's listener answers a key it holds neither a
  link nor a pending join for with the TLS `certificate_revoked` alert. The
  dialing computer then forgets its link, unless its own store changed since
  that dial began, in which case the next dial decides.
- Stopping: a session authority forgets its links when networking stops, and
  each connected session sends `unlinked` before it closes.

A session computer that crashes, or is not connected when it stops, leaves the
other side's record behind, because it returns with a new identity that nothing
connects to the old one. The user unlinks that record by hand.

## Bounds

Nearby invitations share the eight invitation slots. A new offer from the same
key replaces that key's unconfirmed nearby invitation. The joiner keeps at most
eight offers. Offers, codes, nonces and pending grants live in memory only; the
durable records are the existing outbound joins, receipts and links.

## Evidence

Authority tests cover binding, early and late approval, grants in the commit,
wrong key and name, decline and expiry. An exchange test runs both computers
over real TLS on loopback and checks that both derive the same code and end up
linked with the ticked grants. The real two-computer run on the laptop and the
Linux desktop is the acceptance test.
