# cmdr-webdav details

Must-knows and the module map: `CLAUDE.md`. This file carries the decisions.

## The connection model

HTTP holds no session that liveness depends on (a server's session cookie only saves work). "Connected" means the last
request that reached the wire came back; "disconnected" means one failed with a transport error
(`reqwest::Error::is_connect` / `is_request`, mapped to `VolumeError::DeviceDisconnected`), or that the server went
silent under a waiting request (§ "Silent or slow"). `connect_webdav_volume` reads the account's secret from the
`CredentialStore` (service `scheme://host:port`, scope `username`; nothing stored is `NeedsCredentials`), builds a
`WebdavClient` (`user_agent("Cmdr")`, a 10 s connect timeout and no `read_timeout`, redirects off, a cookie jar (§
"Session cookies"), plus a pool-free twin for the silence probe), and proves it with one `PROPFIND Depth: 0` on the
root. That probe also settles how the client signs in: Basic on every request, or Digest, which can hand over to Basic
once where the server offers both (§ "Digest"); `WebdavClient::send` puts the sign-in on, so ❌ no request goes out
through `RequestBuilder::send`. The probe rides `tokio::select!` against the cancel token; a cancel leaves nothing
behind. On success the backend records the PII-free analytics event `webdav_connected`.

**Decision: the client turns every response decoder off and the crate declares `http2` itself.** The app's reqwest has
`gzip` and `http2` unified in through `genai`, which `cmdr-webdav` built alone never saw. Decoders: a file manager
copies bytes, so a file served with `Content-Encoding: gzip` (a `.gz` handed out as-is, or a server compressing on the
fly) must copy as the bytes the server holds, at its `Content-Length`; with `gzip` on, reqwest decoded it and dropped
the length. The builder sets `no_gzip`, `no_brotli`, `no_deflate`, and `no_zstd`, and the test build turns every decoder
on through a dev-dependency so `transport_test.rs::an_encoded_file_reads_back_as_its_stored_bytes` runs against the
client the app ships. `http2`: so this crate's own tests negotiate what the app does; the gap hid a GCS-only HTTP/2
refusal from `cmdr-s3`'s live suite (`crates/cmdr-s3/DETAILS.md` § "Connecting"). `transport_test.rs` fails to compile
without it (2026-10-02).

### Digest

Some servers (a hardened Apache, older NAS firmware) take only Digest (RFC 7616): the client proves it knows the
password with a hash over the method, the request target, and a nonce the server hands out, so the password itself never
crosses the network. `digest.rs` reads the challenge and signs, pure; `transport/sign_in.rs`'s `Auth` holds which
sign-in a client uses.

**Which one: over `http`, Digest wherever the server offers one Cmdr can answer, with Basic as the way back where it
offers that too (§ "Both offered"). Over `https`, Basic wherever it's offered.** The probe finds out:

- **Over `http` it asks first, with no sign-in on it** (`ask_how_to_sign_in`), and reads the 401. ❗ That's what keeps
  the password off the wire where the root wants Digest. It costs one small request per connect (two where guests may
  look), on the pool-free client, so a session cookie a server sets for nobody never reaches the jar.
- ❗ **A 207 to that is asked again with a write.** An Apache with its `Require` inside
  `<LimitExcept GET HEAD OPTIONS PROPFIND>` answers a guest's PROPFIND and wants Digest for the rest, so the one
  question would leave Basic in place and put the password on every later request. The write is a `MKCOL` on the connect
  root, which just proved it exists, so RFC 4918 § 9.3.1 makes it a 405 (`write_question`). It carries an `If` naming an
  entity tag nothing has, for the root deleted in between, which a bare `MKCOL` would make again.
- **What the 401 says decides**: Digest with no Basic beside it signs in with Digest, or is `AuthMethodUnsupported` with
  the password never sent when Cmdr can't answer it. A Digest Cmdr can answer with Basic beside it goes over Digest too,
  if it was the PROPFIND that got the 401. Anything else, Basic beside a Digest Cmdr can't answer, a 401 naming only
  other schemes (Bearer, NTLM) or none and an answer that isn't a 401 included, leaves Basic in place, tried as ever:
  some servers take it unsaid. Only its refusal is then `AuthMethodUnsupported`.
- **A question that gets no answer ends the connect.** Deliberate: failing beats sending the password blind.
- **Over `https` Basic goes out at once**, under TLS, and a 401 offering Digest and no Basic is answered with Digest.
  **Known limit**: an `https` server that wants Digest only for writes takes the probe's PROPFIND, so Basic stays
  (inside TLS), its folders list, and every write is refused.
- **Known limit**: an `http` server open to everyone at the root, where only a subfolder wants Digest, answers neither
  question with a 401, so Basic stays, the password goes out in the clear on every request, and the subfolder is
  refused. **Decision: no undecided state and no move from Basic to Digest mid-session. Why:** a server with optional
  sign-in shows a signed-in person more than a guest without ever sending a 401, so an undecided client would quietly
  show less; and one mixing Basic and Digest folders would lose its Basic ones.
- ❗ **A Digest-only server is never sent the password**, the silence watch's `ping` included (over Digest it goes
  unsigned: any status proves the server is there). The way back to Basic is a value the client holds
  (`DigestSignIn::fallback`), there only when the connect saw Basic offered. Pinned on everything the server saw:
  `volume/digest_test.rs::a_digest_server_never_sees_the_password`.

#### Both offered

A plain `http` server that offers Basic and Digest gets Digest, so the password doesn't cross the network. But a server
can offer Digest and do it badly while its Basic works: an account missing from the Digest list, a proxy that rewrites
the path the signature covers, a folder that takes only Basic, a nonce that never holds. So `transport/sign_in.rs`'s
`BasicFallback` goes back to Basic, ❗ only after Digest was turned down for good, and stays there only once Basic got
through where Digest hadn't.

- **At the connect**, a signed probe answered with anything but a listing is asked once more over Basic, and that answer
  decides. A connection that broke ends the connect, with no password sent.
- **Afterwards, a signed request that ends in a 400, or in a 401 that offers Basic**, once its nonce retries are spent,
  goes again over Basic. If that gets through, the client is on Basic for the rest of its life. If not, Digest's refusal
  is the answer and the client stays on Digest: a folder this account may not open says no to both. ❗ "Through" is a
  success, a redirect, or a refusal about what's at the path (`got_through`'s list), ❌ not every status that isn't an
  auth one: a rate limiter's 429 never looked at the password.
- ❗ **A 401 that doesn't offer Basic never gets it**, so a Digest-only folder inside such a server is as safe as a
  Digest-only server.
- **A streamed `PUT` goes out once**, so a refused one is asked about with the same `PUT`, empty and under an `If`
  nothing meets (`upload_question`), and that request goes through the rule above. If Basic gets it past where Digest
  didn't, the upload answers the fault `NonceRanOut` gives, and the engine's next try goes over Basic. If neither does,
  or Digest does and the answer was a 400, the refusal is final and ❗ the file isn't sent again. A nonce that sat and
  is checked first finds out before the first byte, and the file itself goes over Basic.
  - ❌ Not the folder's `MKCOL`, which a Digest-only client asks. **Why:** it says yes while the server refuses this one
    file (a name it won't have, a file this account may not write), so the file went up three times, and the refusals
    counted against Digest: the next healthy upload went over Basic, got through, and left the client there.
  - It asks for nothing that changes: httpd 2.4.72 and rclone 1.76.1 answer 412 and Nextcloud 35.0.3 412 or, on a new
    name, 404. nginx 1.29.8 ignores `If` and leaves an empty file, which goes with the clean-up every refused upload
    gets (curl, 2026-12-23).
- **A nonce may not last an upload**: a server that judges it once the body is in calls it `stale` every time, and says
  yes to anything short. So the second refusal in a row that's about the nonce alone sends the next upload over Basic as
  the test, which is the engine's third and last try. If that's refused too, the client stays on Digest. ❗ Refusals of
  `PUT`s that were in flight together count once (`stream_refused`): one nonce running out under four parallel uploads
  isn't four in a row.
- ❗ **A 400 to an upload without a length that gets past empty is about the length** (§ "An upload of unknown length"),
  ❌ not about the sign-in.
- **A reconnect keeps to one failed sign-in**: `LastSignIn` on the volume follows the client, so a dial knows which
  sign-in the last one ended on and uses that one alone where both are offered. It's forgotten when it's refused, so a
  person signing in gets both tried. A 400 to the signed probe forgets it too: it judged no password, and the volume
  would otherwise stay down with nothing to ask a person.
- **A root guests may list keeps Basic**: a signed PROPFIND proves nothing there, and a server that ignores the Digest
  sign-in could show less without a word.

**When the password still crosses the network over `http`**:

- on every request: to a server that offers only Basic, offers it beside a Digest Cmdr can't answer, names neither, or
  lets guests list the root and offers Basic for a write (or answers neither question with a 401); once a client that
  was offered both fell back; and after an unattended reconnect of any client that ended on Basic, though the server has
  come to offer both since
- once per request: over a client on Digest that was offered both, each time a request ends in a 400 or in a 401 that
  offers Basic, whatever the reason, a closed folder or a name the server won't have included. A refused upload can send
  it twice: the question about it, and the clean-up's DELETE
- on the third try of an upload whose first two were turned down over the nonce
- at the connect: once, when the signed probe didn't get a listing, a wrong password or a 5xx included

**Known limit**: someone who can change the traffic can strip the Digest offer, add a Basic one, or answer 401 to every
signature, and get Basic. Over `http` nothing here can tell. ❗ Someone who can only listen, but may write to the same
server, can bring it about too, with a request that fails over Digest alone: the `Authorization` header repeats the
path, so an httpd at its stock 8,190-byte header limit answers 400 to a signed path of 7,960 encoded bytes and serves it
over Basic (httpd 2.4.72, curl, 2026-12-23), and a client that opens such a folder stays on Basic. The sheet's `http`
warning stays (`apps/desktop/src/lib/servers/DETAILS.md`).

Pinned by `volume/digest_fallback_test.rs` against `AuthGate`, which gets Digest wrong in each of these ways. No Docker
fixture offers both.

#### Signing and nonces

**What it speaks**: `MD5`, `MD5-sess`, `SHA-256`, `SHA-256-sess`, `qop=auth`, and RFC 2069's form for a server naming no
`qop`; the strongest hash wins when several are offered. A non-ASCII username goes as `username*` where the server says
`charset=UTF-8`, hashed where it says `userhash=true`, else as raw UTF-8, like curl. Not spoken, so
`AuthMethodUnsupported`: `auth-int` alone (it hashes the body, which a streamed upload would have to read twice for),
`-sess` without `qop` (the server has no client nonce to work the hash out from), and SHA-512-256 (the RFC's own example
of it, § 3.9.2, was computed with a truncated SHA-512, so what a server means by it is a guess). `rspauth`, the server's
own proof, isn't checked: it covers neither the headers nor, under `qop=auth`, the body, so over `http` it would promise
more than it holds.

**A nonce runs out**, after 300 s on a stock Apache (`AuthDigestNonceLifetime`). `DigestSession` is one client's nonce
and its count, behind a lock every request takes for the moment of signing:

- **A request that can go again does.** Up to three times on a 401 with `stale=true` (`STALE_RESENDS`): the server says
  the password is fine, and where a nonce is good for one request, parallel ones take it from each other. ❗ Once on a
  401 that only brings a new nonce where the server had already taken this one from us (`Refusal::PerhapsExpired`: some
  servers never say `stale`), since it may be the account's. Anything streamed aside, every body here is in memory, so
  `Request::try_clone` hands it over.
- ❗ **A nonce the server never took, refused without `stale`, is the password being wrong, and ends there**
  (`Refusal::Final`). So over `http` a connect with a wrong password is ONE failed sign-in, two where the server offers
  both, and the unattended reconnect's one try is always one; over `https` a Digest server counts two, the refused Basic
  and the Digest answer, and a typed `http` address whose `https` twin answers can cost all of them. A password changed
  on the server mid-session costs one extra attempt, once, since it looks like an expiry until the second refusal.
- ❗ **A refusal that names another realm than the request was signed for isn't about the account**, so it gets the one
  extra try too. A nested folder with its own `AuthName` leaves its challenge in the session, and when it refused this
  account, the next request anywhere else read as a wrong password: "no permission" on an open folder (httpd 2.4.72, a
  second `<Directory>` with another user file, 2026-12-22).
  `digest_test.rs::a_refused_folder_with_its_own_realm_costs_the_others_nothing`.
- ❗ **Still stale after all that is `ConnectionTimeout`, for every operation** (`NonceRanOut` on the answer, read by
  `errors::map_refusal`), a transport fault the engine tries again, ❌ never `PermissionDenied`: the server said the
  account is fine. With 12 parallel PROPFINDs on an Apache at `AuthDigestNonceLifetime 0`, 207–217 of 240 came back and
  the rest were this fault.
- ❗ **The connect probe signs again for one `stale`, and takes the second for a wrong password**
  (`CONNECT_STALE_RESENDS`): it's alone on a nonce just handed to it, so only a faulty server says it twice, and a fault
  here would have the unattended reconnect retry one failed sign-in after another.
- ❗ **Where guests may look, an answered look proves nothing** (`Judged::Writes`): the server never read the sign-in,
  so only writes count as the nonce being taken. The connect can't tell a wrong password there either; the first write
  does. A nonce that sat unproven for longer than `NONCE_TRUST` gets the one extra try, since nothing else could have
  shown it ran out; with a wrong password that's one more failed sign-in per write after 25 s idle.
- **`Authentication-Info: nextnonce` is adopted** (Apache sends one in the last 30 s of a nonce's life), except under
  `-sess`, where servers disagree on whether the hash moves to the new nonce; a client may always wait for the 401.
- ❗ **A streamed `PUT` goes out once, so its nonce is checked first.** One not signed with (and taken), or issued, in
  the last 25 s (`NONCE_TRUST`) is renewed with one `PROPFIND Depth: 0` on the connect root before the first byte (where
  guests may look, the `MKCOL` above on the upload's own folder, ❌ not the root, which the account may be refused while
  the folder takes it). 25 s, ❌ not a minute: an Apache answer that brought no `nextnonce` proves the nonce has over 30
  s left, so nothing in that window can run out. ❗ An answered GET doesn't count as "taken" here: `mod_dav`'s
  documented setup (`Require method GET POST OPTIONS`) asks a PROPFIND to sign in and never reads a GET's sign-in, so an
  hour of downloads would pass a dead nonce off as fresh. A nonce ages from the moment it was SIGNED with, ❌ not from
  the answer: servers judge it as the request arrives, and an hour's upload answers an hour later. A renewal the server
  refuses is the write's answer (`PermissionDenied`), with no byte of the file sent.
- **A `PUT` refused as `stale` anyway is the same `ConnectionTimeout`**, and the engine's per-file retry runs the file
  again on the nonce the refusal brought.
- ❗ **One refused without `stale` asks about its FOLDER first** (the same `MKCOL`, on the new nonce; a client with a
  way back to Basic asks about the upload itself, § "Both offered"): a 401 is final (a 5xx too, which says nothing), any
  other answer makes it that fault. ❌ Not a PROPFIND on the root: Apache refuses a folder the account may not write to
  exactly this way, with a plain 401 and a new nonce, so the root's yes would stream a big file three times over and
  report a timeout for what is "no permission". A server that allows the `MKCOL` and refuses the `PUT` with a 401 still
  gets that: up to three uploads, and a timeout.

- **An upload of unknown length follows the same rules** (§ "An upload of unknown length"), and so does its measured
  resend, which a whole extra decode may have put past `NONCE_TRUST`. Its refusals go through `refused_upload`, ❗ which
  takes the whole answer: on the status alone, a nonce that ran out reads as "no permission".

(Verified on httpd 2.4.72, `webdav-fixture`'s image. `nextnonce`'s 30 s, `stale=true`, the renewal, the refused `PUT`
and its next try, and Digest over a pinned self-signed certificate: `AuthDigestNonceLifetime` at 33 s and 3 s and
`TLS=self-signed`, 2026-12-21. A GET answered 200 on a nonce past its 3 s lifetime under
`Require method GET POST OPTIONS`, where a PROPFIND on it got `stale=true`: `curl`, 2026-12-22. The `LimitExcept`
server, a closed folder's 401, and `AuthDigestNonceLifetime 0`: a scratch cell and the access log, 2026-12-22. Uploads
with and without a length, some longer than the nonce lived, on httpd at `AuthDigestNonceLifetime` 3 and 0, lighttpd
1.4.85 `mod_auth`, and WsgiDAV 4.4.1: a scratch cell, 2026-12-22.)

**What the `MKCOL` answers on a root that exists** (curl, 2026-12-22): 405 on Apache 2.4.72, `If` or not; on Nextcloud
35.0.3 405 bare and 412 with it; on rclone 1.76.1 201 bare (changing nothing) and 412 with it. On a name nothing holds,
the `If` keeps Apache (412), Nextcloud (404), and rclone (412) from making it; nginx 1.29.8 ignores it and makes the
folder, so there a root deleted between the connect's two questions, or an upload's folder somebody deleted mid-copy,
can come back empty. `If-Match: *` isn't the way: rclone ignores it.

Pinned by `src/digest_test.rs` (the RFCs' examples, hostile headers, the session's rules), `volume/digest_test.rs`
(against `volume/auth_gate.rs`, a sign-in in front of the fake server, which checks every answer with its own arithmetic
and refuses a repeated count or a `uri` that isn't the request's), and the Digest cells in `integration_test.rs` and
`conformance_test.rs`. The parser is fuzzed (`fuzzing::challenge`, the `webdav_challenge` target).

### Session cookies

**Gotcha: Nextcloud verifies the Basic password on every request that brings no session cookie**, and that check is a
deliberately slow hash. Every authenticated DAV request cost ~145 ms on a quiet host (even `OPTIONS`; unauthenticated
`status.php` answers in 7 ms) and 300–750 ms on a busy one; sending back the cookies the first answer set brings it to
15–45 ms, PROPPATCH and the writes included (verified on the Nextcloud 34 fixture with curl, with and without a cookie
jar, 2026-10-13). The cost is CPU on the server, so parallel requests contend: the Nextcloud suite's cells took 8–22 s
and timed out at 30 s under load, with one cell's 35 requests spanning 11 s alone.

**Decision: the main client keeps a reqwest cookie jar (`cookie_store(true)`, the `cookies` feature, which the app's
manifest declares too) and still sends Basic on every request.** Basic stays so an expired or dropped session falls back
to the password in the same request rather than a 401 round trip. Nextcloud skips its CSRF check for a session that
signed in through DAV Basic auth, so the writes work on it. The jar lives in memory with the client and dies with it, so
a reconnect starts fresh; servers that set no cookie see no change. The pool-free silence twin keeps no jar: its
`OPTIONS` proves only that the server answers.
`transport_test.rs::the_next_request_brings_back_the_session_cookie_and_the_password` pins both halves.

**An instance is a name and a root over a shared client.** `WebdavVolume` is `{ name, root, inner }`, the same split
`crates/cmdr-sftp/DETAILS.md` § "The connection model" describes, and
`WebdavVolume::sharing_connection(name, remote_root)` builds another instance over the same client with no re-probe. It
is pure, it goes in through the registry's non-retiring replace, and it is deliberately not `Volume::rerooted`; that
section has why. `set_redial_root` moves the root the next re-probe asks for, once an edit is accepted: ❗ a reconnect
PROPFINDs the root, so a place whose old root was since deleted would otherwise never come back. `inner.params` sits
behind a `std::sync::RwLock` for it, read through the `params()` snapshot.

The probe's answers, in connect terms:

- **A transport failure, `is_timeout`**: `TimedOut`.
- **A certificate macOS refused on trust (the `rustls::Error` under it)**: `CertificateNeedsApproval`, a prompt a person
  may pin (§ "Trusting a self-signed certificate").
- **A certificate refused for any other reason (revoked, malformed, badly signed)**: `CertificateRejected`.
- **A TLS handshake that broke anywhere but the certificate, and any other transport failure, `is_connect` /
  `is_request`**: `Unreachable`.
- **207 with a `multistatus`**: connected.
- **207 without one, 200, 404, 405, any other 4xx**: `NotAWebdavServer`.
- **401 to a sign-in the server offers (Basic, or a signed Digest answer)**: `AuthenticationRejected`.
- **401 to Basic from a server that doesn't offer it (NTLM, Negotiate), or a Digest Cmdr can't answer**:
  `AuthMethodUnsupported`.
- **403**: `AuthenticationRejected`.
- **5xx**: `Transport`.

## The error table

`errors::map_refusal(response, path, attempted)`, by status (a stale Digest nonce aside: § "Digest").
`Attempted::TakingAName` is set by `create_directory` (MKCOL) and a new file's conditional PUT (`If-None-Match: *`),
`MovingToAFreeName` by a no-clobber MOVE (`Overwrite: F`); everything else is `Reaching`. The two differ on 405 alone: a
MKCOL's says the name is taken, a MOVE's that the server has no MOVE (nginx answers it so when `dav_methods` leaves MOVE
out), so there it's `NotSupported`.

| Status  | `Reaching`            | taking a name   |
| ------- | --------------------- | --------------- |
| 401/403 | `PermissionDenied`    | same            |
| 404     | `NotFound`            | same            |
| 405     | `NotSupported`        | see above       |
| 409     | `NotFound` (ancestor) | same            |
| 412     | `IoError`             | `AlreadyExists` |
| 423     | `IoError` errno EBUSY | same            |
| 501     | `NotSupported`        | same            |
| 507     | `StorageFull`         | same            |
| other   | `IoError("HTTP nnn")` | same            |

The two path-carrying variants carry the path, never the server's wording (`crates/cmdr-sftp/DETAILS.md` § the error
policy has the reasoning; it is the same here). Transport errors: timeout → `ConnectionTimeout(path)`; connection gone →
`DeviceDisconnected(volume_id)`; a body cut mid-way (`is_body`, `is_decode`) → `AnswerCutOff`, as does a GET whose body
ends before the length the server named (`WebdavReadStream::ended_short`), and a PROPFIND answer that ends before its
`multistatus` is closed. Per-request budgets: 60 s on a PROPFIND (`PROPFIND_BUDGET`), 10 min on MOVE, COPY, DELETE,
MKCOL, and a new file's in-memory PUT (`MUTATION_BUDGET`); the streaming PUT and GET have none (`transport.rs` has the
`read_timeout` reasoning, `streams.rs` the download idle budget).

**Decision/Why a cut body is `AnswerCutOff`, ❌ not `DeviceDisconnected`.** The server had just answered, and may only
have dropped one body nobody read for a while. `DeviceDisconnected` takes the client away and starts the reconnect loop,
so every other transfer and pane on a healthy server would see it go. The engine runs this one again a few times, from
the last byte the disk has. ❌ Not a `ConnectionTimeout` either: that one gets a silent server's minutes, and the media
index pauses a whole drive on it, where one broken photo is skipped. A server that's really gone refuses that next
request, and the refused connection starts the loop. ❌ Not `IoError` either: nothing retries one without an errno, so
one cut body ended a whole transfer.

**A file where a folder should be can't be read off a status.** A MKCOL on a name a FILE holds, and one on a path under
that file, answer differently per server, and neither answer says "file":

- sabre/dav answers by the book: 405 on the file's own name, 409 under it (verified on Nextcloud 34.0.2, by `curl` and
  by the Docker cell, 2026-09-30). Those read as "already there" and "parent missing".
- Apache `mod_dav` answers **400 to everything addressed under a file**, a PROPFIND included, and to the file's own name
  when the URL carries the trailing slash a collection takes, which is how `mkcol` spells it (verified on httpd 2.4.68,
  same way, same date). That is an unclassified `IoError`. From 2.4.72 a MKCOL there answers **404** instead (400 on
  2.4.71, 404 on 2.4.72, `curl` against both fixture images, 2026-12-15), which reads as `NotFound` on a name that IS
  taken, so the walk looks at the failed level itself too.

**A MKCOL's 201 doesn't mean the folder is new** (rclone 1.76.1 answers it for one that's there, `curl` and the
conformance cell, 2026-12-23), so `mkcol` looks at the name first, except on a Nextcloud, whose 405 is known.

So `create_directory_all` asks: `MakesDirectories::leads_to` is one `Depth: 0` PROPFIND, sent only after a MKCOL was
refused, and the shared walk turns a non-collection at or above the failed level into `NotADirectory(path)`. The walk
reads an unclassified answer to that PROPFIND as "look one level up", which is what gets past Apache's 400. Both servers
are held to it (`conformance_test.rs`, `nextcloud_test.rs`); the walk itself: `cmdr_fs::volume::mkdir_all`.

A `multistatus` entity (`&amp;`) reaches the parser as its own `Event::GeneralRef`, never inside a text node, so
`propfind.rs` resolves it there; a text-level `unescape` would silently drop the character.

## Trusting a self-signed certificate

A home NAS (Synology, QNAP) serves HTTPS with a certificate nobody issued, which macOS refuses. Cmdr trusts one the way
SFTP trusts a host key: on first contact the connect answers `CertificateNeedsApproval` carrying the leaf's SHA-256 (a
`cmdr_fs::volume::tls::CertificatePrompt`, `Unknown` or `Changed`), the sheet shows it, a person pins it, and the next
dial trusts exactly that certificate. Pins live in the app (`cmdr_network::webdav_certificates`, keyed `(host, port)`)
and reach this crate through `VolumeHost::certificates()`, read every time a client is built, so a reconnect sees a pin
approved since the last one.

**Decision: a custom `rustls` verifier that WRAPS the platform one, ❌ not `add_root_certificate`.** `tls_trust.rs`'s
`PinningVerifier` asks `rustls-platform-verifier` first (the same verifier reqwest builds, so macOS's trust store and
rules); a certificate the OS trusts is trusted as ever. Only on a refusal does it compare the leaf's fingerprint with
the pin. **Why**: a self-signed leaf added as a root has to also pass as a CA (it often lacks `CA:TRUE`, or carries a
name that isn't the address typed), so the root route fails on exactly the certificates it's for, and it widens trust
from one certificate to anything that certificate could sign. The pin trusts one fingerprint and nothing else. The
config goes in through `ClientBuilder::tls_backend_preconfigured`, ❗ with ALPN set by hand (`h2`, `http/1.1`): a
preconfigured config is taken whole, and an empty ALPN would quietly pin every server to HTTP/1.1.

**Approvable is narrow, and typed.** Only `verify_server_cert` refuses with the crate's own `ApprovableRefusal` (inside
`CertificateError::Other`), and only for a certificate the OS judged on trust: an unknown issuer, a name or date it
didn't like, or a platform verdict with no closer variant. macOS reports a self-signed leaf as exactly that last one,
`Other("… certificate is not trusted: -67843")` (verified on macOS 27, `webdav-fixture-tls`, 2026-10-20). ❌ Revoked,
unreadable, or badly signed certificates never are. `errors.rs` reads the `rustls::Error` under a connect failure by
type (`tls_trust::tls_refusal`): the wrapper is a prompt, any other certificate error `CertificateRejected`, and
anything else in the handshake (an alert, a protocol mismatch, TLS at a plain-HTTP port, a server that can't prove the
key its pinnable certificate names) `Unreachable`, ❗ so no prompt ever offers to trust a broken handshake.

- ❗ **Reached through `cmdr_fs::volume::tls::causes`, which descends INTO an `io::Error`**: reqwest 0.13.5 nests the
  handshake's `io::Error` (`InvalidData`, holding the `rustls::Error`) inside another of kind `Other`, and
  `io::Error::source` skips what it wraps, so a plain `source()` walk never met it. Before that walk, every self-signed
  server read as `Unreachable`, never `CertificateRejected` (printed off the fixture, 2026-10-20).
- **No re-check before pinning**, unlike an SSH key's two-phase approval: the pin is the fingerprint the person read,
  and only that exact one is ever trusted, so a server that moved to another certificate since meets the next dial as
  `Changed`. That also keeps the crate's capped surface where it is (§ "The public surface is capped").
- **A changed certificate mid-life is a refused reconnect** (`Transient`, like `CertificateRejected`): an unattended
  dial has nobody to ask, so the volume stays down until a person opens it and the connect shows the prompt.
- **The `https`-first probe ignores pins**: a self-signed twin falls back to the typed `http` address (§ "`https` first,
  for a typed `http` address").
- Pinned by `src/tls_trust_test.rs` (the decision table over a scripted platform verifier) and
  `src/volume/tls_trust_test.rs` against `webdav-fixture-tls`: first contact, pin then connect and reconnect, a
  different pin as `Changed`, and TLS at a plain-HTTP port as `Unreachable`.

## Path handling

`paths.rs` is `cmdr-sftp`'s translation with a different root, and both go through
`cmdr_fs::volume::remote_paths::RemoteRoot`: the app spells a file
`webdav://test_user_1@testnas.local:443/Photos/a.jpg`, the server spells it `/Photos/a.jpg`, and the volume is rooted at
`<prefix><remote root>`. The prefix comes from `cmdr_fs::volume::webdav_app_root`, a sibling of the `webdav_volume_id`
the registry keys on. ❗ `webdav://` whatever the transport is: `http` and `https` to one host and port are the same
server, which is the call the volume id already makes.

`remote_root` is normalized to `/` or `/Photos` under the base URL, `..` is resolved lexically BEFORE the containment
check, the prefix and the root are both matched by whole components, and anything outside is `NotFound` (never
anchored). ❗ A bare server-absolute path is refused too; `crates/cmdr-sftp/DETAILS.md` § "Path handling" has the
reasoning, which is the same here. The three root aliases stay, and `query.rs` uses one: `is_root` and
`get_space_info_impl` ask for `/`.

Every body takes the trait's `&AppPath` and does no `std::path` arithmetic (`crates/cmdr-fs/DETAILS.md` § "App paths").
Going down, `WebdavVolume::to_remote_path` is `RemoteRoot::to_remote`; a server path's last name is split on `/` alone
(`mapping::href_name`), since `Path::file_name` on Windows also splits on `\`. Coming back, a row's `FileEntry.path`
(and `get_metadata`'s) is `RemoteRoot::to_app_path`'s TEXT (`row_path_of`), ❌ never the typed `to_app`'s canonical
spelling: panes, tabs, and the listing cache hold that exact text, and a name the app path can't hold yet (a NUL) keeps
its row. `Volume::root` answers `app_root()`, that text as a listed app path, for the same reason. The typed `to_app`
serves only where an `AppPathBuf` is the answer: `PatchSource::patch_app_path` (`app_path_for`). The scan, the patcher,
and `mkdir -p` run through `cmdr-fs`'s typed bodies (`scan_*`, `patch_*`, `create_directory_all`). ❗ A listed member
whose name isn't one plain name is no row, left out and counted (`mapping::members`, a `debug` line per listing): `.` or
`..` (a `%2E%2E` href), where `child_of` plus `to_app_path` would resolve it to the folder itself or its parent and a
delete of that row acts on a folder nobody picked, and a name holding an encoded `/` (`a%2Fb`), which decoded would list
as `b`. `decode_href` keeps dot segments as sent, ❌ never a URL parser's resolution: an absolute-URL href (IIS)
`…/box/%2e%2e` resolved to `box`'s parent and listed under its name. Pinned per server spelling (Nextcloud, Apache,
nginx, IIS, and each hostile one) with crafted `multistatus` bodies in `members_test.rs`, and end to end by
`paths_test::a_member_named_dot_or_dot_dot_is_no_row`. Tests name files through `volume::testing::{at, child}` (a
relative spelling never reaches a volume) and `test_support::typed` for `format!`-built text; the app's suites take
`testing::scratch_dir_at` too (reading it at `cmdr_operations::testing::std_view` where they still build `std::path`
values).

The remote half is what `WebdavClient::url_for` percent-encodes (`urls.rs`: everything but unreserved characters) and
appends a trailing slash to for collections. ❗ `FileEntry.path` is the APP spelling, prefix and all, because a pane
hands what a listing gave it straight back — as does `display_path_for`, the listing-cache patcher's.

Listings are one `PROPFIND Depth: 1` with a body naming
`resourcetype, getcontentlength, getlastmodified, creationdate, getetag, quota-available-bytes, quota-used-bytes`.
`propfind.rs` reads the `DAV:` namespace under any prefix, takes properties only from 2xx `propstat`s, percent-decodes
`href`s, and reduces absolute-URL hrefs to their path text after the authority (dot segments kept). The self entry is
dropped by comparing decoded, slash-normalized paths, never by position (`mapping::self_entry_index`). When no href
matches, a reverse proxy has rewritten the links (a Nextcloud served under a path prefix it doesn't know about answers
without the prefix), so the self entry is the one that carries the collection's name and that every other entry sits
directly inside; a lone entry counts, so a rewritten empty folder doesn't list itself. Two such candidates, or none,
drop nothing. Unit-tested only: no fixture puts a rewriting proxy in front of a server (getcmdr/cmdr#176). With
redirects off, a PROPFIND on a slash-less collection that answers 3xx (nginx and some NAS firmware) is retried once WITH
the slash.

## Which version a file is

A stat and a listing row carry `getetag` as `FileEntry::version`, which is how an edited file's save tells somebody
else's save from its own (`crates/cmdr-operations/DETAILS.md` § "Saving an edited file back"). A server that names no
ETag leaves size and date.

- ❗ **The weak mark is dropped** (`VersionTag::of_etag`): Apache calls a file's ETag weak for the second after a write
  and strong from then on, with the file untouched (`webdav_save_back_test.rs`, httpd 2.4 fixture, 2026-12-27).
- **It outlives the landing MOVE** on `mod_dav` and Nextcloud (the same suite on both, 2026-12-27). On a server that
  makes it from the path, the engine proves the landed file by its bytes.
- **Files open in the person's own apps** (`opens_by_working_copy`) on the staged landing as it is. ❗ A link on the
  server's own disk doesn't show over WebDAV, so a save's MOVE replaces it with a file, as any upload here does.

## New names go out composed

Every path goes out byte for byte (`url_for` percent-encodes the bytes it's given), so an entry stored decomposed (NFD)
is read, deleted, and overwritten under its own spelling. Only a name Cmdr CREATES (an upload's free name, a new folder
or file, a rename's target, a ` (N)` pick, a new archive) goes out composed (NFC): `composes_new_names` answers `true`,
and the app's write layer respells the name through `Volume::spell_new_name`, ❌ never this crate. Downloads keep the
server's bytes.

Why: a WebDAV server on Linux stores the bytes the URL spelled, where web servers, PHP, and scripts match bytes, so a
decomposed `café.jpg` from macOS looks right and breaks every link to it. The decision and which other tools do the
same: `crates/cmdr-operations/DETAILS.md` § "Look-alike names". Unit cells: `src/volume/paths_test.rs`; Docker cells:
`crates/cmdr-operations/tests/backend_suites/webdav_look_alike_test.rs`.

## Write staging

**Decision**: the transfer engine owns staging, and this backend doesn't stage a `CreateOrReplace` write again.
`write_from_stream(CreateOrReplace)` is ONE streaming PUT to the path it's handed, with a `Content-Length` when there's
a length to name (§ "An upload of unknown length" when there isn't), progress every 200 ms from a shared counter, and
cancel by poisoning the body stream (the request aborts). Any failure DELETEs that path best-effort, the same contract
SFTP's truncating open keeps (on a Nextcloud, a big file goes up in chunks instead, as does one of unknown length that
isn't small, still onto that one path: § "Chunked uploads (Nextcloud)"). ❗ That DELETE can come before the server even
opened the file: `mod_dav_fs` reads the dropped PUT on its own schedule and then stores the truncated body, after the
DELETE answered 404 (1 in 10 cancelled uploads on the stock Apache fixture under `--stress-count 10`, 2026-10-25, #732).
So the volume answers `cut_off_write_may_land_late`, and the engine's background cleanup pass asks the temp's name again
a moment later (`crates/cmdr-operations/src/transfer/leftover_cleanup.rs`). **Why**: the engine stages every write here
(`write_is_single_shot` keeps its `false` default, `crates/cmdr-operations/src/transfer/DETAILS.md` § "File writes are
staged"), so the path IS its `.cmdr-tmp-*` temp, and its landing MOVE (`rename(force = false)`, `Overwrite: F`) is what
gives the bytes the user's name and refuses a taken one. A second staging layer under that temp buys nothing and costs a
second MOVE per file plus a second temp in the user's folder (measured on the stock Apache fixture, 2026-09-23: 1 PUT +
2 MOVEs per new file with it, 1 PUT + 1 MOVE without; pinned by
`crates/cmdr-operations/tests/backend_suites/webdav_wire_cost_test.rs`). ❌ **Rejected: a capability saying "my write is
already staged" so the engine skips its own.** The backend's temp would sit outside everything the engine's staging
carries: the in-flight ledger and its crash sweep, the pane hiding by ownership, the `LandingName` refusal, the
` (recovered)` rescue, and the discard of an unplaced temp. One owner keeps one source of truth.

**`CreateNew` still stages here**: a PUT to `<dest>.cmdr-tmp-<uuid>` (`cmdr_fs::staging::temp_sibling_name`, shortened
to fit the server's name limit), then a MOVE onto `dest` with `Overwrite: F`, which Apache `mod_dav` and sabre/dav both
refuse with 412 over a taken name (mapped to `AlreadyExists`; the conformance cell and
`nextcloud_test.rs::the_write_path_lands_a_file_byte_exact_on_sabre_dav` pin each); § "A new file never replaces one"
has what makes that refusal trustworthy anywhere else. A conditional PUT (`If-None-Match: *`) straight to `dest` would
refuse too, but after it failed for any other reason nothing says whether what's at the name is our partial or another
writer's file, so the cleanup couldn't be both safe and complete. The engine sends `CreateNew` here only once its own
landing MOVE was answered 501 or 405, and is refused before a byte goes up. `copy_within` is one COPY with
`Overwrite: T`, `Depth: infinity`, progress reported once with the source's PROPFIND size.

**A byte count that disagrees with `size` is a failed write**, in either direction, and whatever the PUT stored is
DELETEd. From the engine that path is its temp, so the landing never runs and the user's filename never sees it. All
three shapes are pinned by a cell in `volume/integration_test.rs`:

- **A source that ends EARLY** ends the request from our side (hyper's `NotEof`), which `reqwest` reports with the same
  predicate a dropped connection answers. ❌ Reading it as `DeviceDisconnected` would flip the whole volume offline over
  one stale `size`, so `ended` plus `fetched != size` turns it into an `IoError` naming both numbers.
  `a_source_that_ends_early_never_reaches_the_users_filename` fails with `Err(DeviceDisconnected(…))` if that arm goes.
  ❗ This arm has no alignment escape and cannot grow one: hyper's poll gate closes only once `Content-Length` is
  SATISFIED, and a short source never satisfies it, so the body is polled until the source answers `None`.
- **A source that yields MORE** is the sharper one: hyper TRUNCATES the body at `Content-Length` (verified on hyper
  1.10.1, in its HTTP/1 encoder's `Kind::Length` arm, 2026-09-01), the server stores the prefix and answers 201, and
  nothing on the wire is wrong. Only the count this side kept says the file is short.
  `a_source_that_overruns_its_promise_never_reaches_the_users_filename` fails with `Ok(150000)` if that arm goes: a
  truncated file the engine would then land at the user's name, reported as a success.
- **A source that yields more on a PIECE BOUNDARY** is the same fault where a naive count cannot see it, and it is why
  the body reads ahead. hyper stops POLLING the moment the promise is met, so a source whose pieces divide `size`
  exactly is never asked again and every count agrees with the promise. Measured before the read-ahead existed: 200,000
  bytes in 50,000-byte pieces against a promised 150,000 answered `Ok(150000)`, and the prefix went to the user's
  filename (`webdav-fixture-apache`, 2026-09-02).
  `a_source_that_overruns_on_a_piece_boundary_never_reaches_the_users_filename` is the cell.

### The read-ahead, and its two counters

The body's `unfold` pulls the NEXT piece out of the source before handing the current one over. That one line is the
over-long guard: whether or not hyper polls again, "the source still had bytes" is already on record when the PUT
returns. It costs one extra piece held in memory (the piece was going to be allocated anyway) and buys back the case
above.

It also splits one number into two, and ❗ they are not interchangeable:

- **`fetched`** — bytes pulled OUT of the source. The guard's number, and what `write_from_stream` returns. Only this
  one can count a piece hyper never asked for, which is the entire point.
- **`handed`** — bytes given TO the body. What progress reports, clamped to `size`. This is the same quantity the bar
  has always shown, so the read-ahead changes nothing a user sees. ❌ Reporting `fetched` would run the bar one piece
  ahead of the wire and could show 100% before the last bytes are sent, which invites a cancel at the worst moment; the
  clamp is there so an over-long source on its way to being refused cannot push it past 100% either.

On every success the two are equal, and both equal `size` when there was one. A body of unknown length keeps both
counters and the read-ahead, though it has no promise to hold the source to: what the read-ahead sees early there is the
source's end, and its failures.

**Cancellation.** The `unfold` answers a cancelled token before it pulls or hands over anything, so a cancelled upload
puts no further byte on the wire; the piece read ahead is dropped with the stream state, having never been sent, and
whatever the PUT stored is DELETEd on the way out. `a_cancelled_upload_leaves_neither_the_destination_nor_a_temp` holds
that here, and the app's `webdav_integration_a_cancelled_upload_leaves_nothing_behind` holds it through the whole
transfer pipeline. ❗ The crate cell's source is deliberately slow (16 pieces, 40 ms each): cancellation reaches this
backend through the 200 ms progress tick, so a body that outruns one tick can only ever be cancelled before its first
byte, which is not the case worth guarding.

## A new file never replaces one

`create_file` (New file, Paste as file, an agent's `create_file`) and a `CreateNew` stream (`new_file.rs`) may not empty
or replace what holds the name, on any server.

**`create_file` doesn't trust `If-None-Match: *`.** A single conditional PUT to the name was the whole guard once, and
two real servers ignore it: a PUT onto a taken name answered 204 on nginx and 201 on rclone, the old content gone, while
Cmdr reported success and a second paste overwrote the first `pasted.txt`. All of them refuse `Overwrite: F`:

| Server                                     | `If-None-Match: *` PUT, name taken | MOVE `Overwrite: F`, name taken | Empty PUT, no length |
| ------------------------------------------ | ---------------------------------- | ------------------------------- | -------------------- |
| nginx 1.29.8, `ngx_http_dav_module`        | ❗ 204, replaced                   | 412, kept                       | ❗ 500               |
| rclone 1.76.1 `serve webdav`               | ❗ 201, replaced                   | 412, kept                       | 201                  |
| httpd 2.4 `mod_dav`, Nextcloud (sabre/dav) | 412, kept                          | 412, kept                       | 201                  |

(verified with `curl` and the crate's cells against each in Docker, 2026-12-23. nginx was built from source with
`nginx-dav-ext-module` 3.0.0, which gives it the PROPFIND Cmdr connects with; point `CMDR_WEBDAV_TEST_URL` at one to run
the cells there.)

So, in order:

1. **A look** (`Depth: 0` PROPFIND): a taken name is `AlreadyExists` before anything goes up, which is also what a
   numbered paste climbs on. ❗ Any answer but 404 ends it; a name that can't be looked up isn't free.
2. **The question**, the first time in a folder on a connection: two empty `.cmdr-tmp-*` siblings, and a MOVE of one
   onto the other with `Overwrite: F`. Only a 412 is a yes. A MOVE that goes through is a no, and the write is refused
   with `NoOverwriteGuard`. A 403, 405, or 501 means there's no MOVE to be had, so the other header is asked the same
   way: a PUT onto the second sibling under `If-None-Match: *`. A 412 to that lets `create_file` send its one
   conditional PUT to the name, and nothing else is a yes (a 403 to the MOVE is then `PermissionDenied`, a 405 or 501
   `NoOverwriteGuard`). Any other answer (no room, a lost connection) is that failure, and is asked again next time. By
   folder because one address can be several backends (nginx `location`s).
3. **The PUT**, to a third sibling. ❗ With `Content-Length` even at 0, which `reqwest` leaves out and nginx answers 500
   to. ❌ Never add that header to a PUT on the name itself: the 500 was what kept New file from emptying a file there.
4. **The MOVE** onto the name, `Overwrite: F`. A refusal takes only the temp away.

**What's left between a check and a write.** Between Cmdr's look and its MOVE, nothing: the server judges the MOVE.
Inside the server, its own check and rename (nginx, httpd, and rclone stat, then rename), which no client can close. A
server that changes how it treats `Overwrite` mid-connection isn't noticed until the next connect. One whose rights
change is: a MOVE onto the name refused for anything but a taken name drops the folder's answer, and the next new file
asks again.

**A streamed write (`CreateNew`) takes no `If-None-Match` for an answer**: an upload cut off half-way would leave a
partial at the person's name, with nothing to say whose it is. `create_file`'s bytes are in memory and few, and there
the choice is that or no new file at all.

**A Nextcloud keeps the one conditional PUT** (told by the connect probe's `nc:creation_time`, as `keeps_dates` is): it
honors the header, and a share may let an account add files without moving or deleting them. There a direct PUT answers
201 while the temp's MOVE and its DELETE both answer 403, so staging would break New file and strand a temp nobody can
remove (verified on Nextcloud 35, a share with permissions 5, `curl`, 2026-12-23). It isn't asked the question either:
its trash would keep both files. ❗ The same rights on any other server (httpd, say) do leave the question's two empty
siblings, once per folder and connection: nothing this account sends can remove them.

**A no-clobber MOVE looks first, and doesn't ask** (`refuse_if_taken`, for `rename(force = false)` and a folder going
back in `delete_aside.rs`). `Overwrite: F` still goes out and still decides, but a server that ignores it would replace
what's at the name, a whole folder included, and a copy's conflict check may be hours old by its landing. So a
`Depth: 0` PROPFIND goes out beside the source's own: one request more per MOVE, no round trip more. None where the
refusal is known (a Nextcloud, a folder that showed it to a new file), and none for a name that differs from the source
by case alone, which may be the source itself. What's left on a server that ignores the header is the one round trip
between that look and the MOVE.

**Rejected: asking the question there too.** It would put two scratch files in every folder a copy, move, or rename
touches, on servers that behave, and a no would have to refuse every upload to a server that takes them today.

**Rejected**: keeping the direct PUT wherever `If-None-Match` proves itself, MOVE or not. A PUT that dies half-way would
leave a partial at the person's name.

Cost: one PROPFIND, one PUT, and one MOVE per new file, plus five small requests the first time in a folder (six where
MOVE isn't to be had, and then two per new file). Cells: `new_file_test.rs` (the fake ignores `If-None-Match`, and
`Overwrite` on request) and the app's `webdav_new_file_test.rs`.

## An upload of unknown length

A single `.gz` or a `rar -si` entry shows its length only at its end (`StreamLength::Unknown`). Measuring it first costs
a whole extra decode, so it goes up as it decodes: a `PUT` with no `Content-Length` (chunked on HTTP/1.1, plain frames
on HTTP/2), to the source's own end. Every real server we've asked stores it (§ "What a real server answers").
`unknown_length.rs`, over the same `stream_put` as any upload. A write of known length is untouched by all of it, on the
wire and in its guards.

- **A small one has a known length after all** (`read_ahead.rs`). Before the first request, `put_streaming` reads the
  source until it ends or runs past 1 MiB (`READ_AHEAD`). One that ends goes up as a file of known length: one `PUT`, no
  question after it, no chunked upload on a Nextcloud, and nothing for a server that wants lengths to refuse, one
  already settled as such included. One that doesn't goes up as below, from the bytes in hand. The limit is small
  because every parallel upload holds up to that much, plus the piece that ran past it.
  - No request is open meanwhile, so a pause that parks the source leaves no body silent, a Cancel is heard on the
    progress tick (`ticking`, at zero bytes), and a source that fails has sent nothing.
  - ❗ Known by the source's END alone, ❌ never by its `total_size`: the caller said nobody vouches for that.

- ❗ **A failure CUTS the body, ❌ never ends it.** With no promised length, a clean end IS the claim "that was the
  whole file", so a source that fails yields an `Err` into the body and hyper drops the connection without the last
  chunk's mark. Apache and nginx then keep nothing; rclone and Nextcloud keep the prefix, so the target is DELETEd as
  after any failure.
- ❗ **A 2xx isn't believed until the server repeats the length.** A proxy or FastCGI hand-off that doesn't speak
  chunked bodies can answer 201 and store zero bytes, or a part, and neither side has a number to notice by. So one
  `Depth: 0` PROPFIND asks for the stored length (`confirm_stored`), and anything but exactly the bytes the source
  yielded, a missing `getcontentlength` included, removes the target. Costs one request, only for these uploads. ❌ Not
  a HEAD or the PUT's own answer headers: the PROPFIND is the listing the user will see, and every server here answers
  it.
- **An upload that didn't take goes again with its length** (`VolumeError::LengthRequired`): the engine measures the
  file and sends it once more, spending no retry attempt (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A
  source of unknown length"). A wrong guess costs that one more upload, and ends with its own refusal.
- **What counts as not taking** (`LengthNeeded`): a stored length that's off, or none to check by; a 2xx before the body
  ended; a connection that ended with no answer, mid-body or after it, while the server answers a fresh `OPTIONS` within
  `REQUEST_BUDGET`; and ANY refusal of the `PUT` but the ones that state a fact the same file would meet with its length
  too: 401, 403, 404, 409, 413, 423, 507. ❗ Any, because few servers refuse such a body well: a proxy's 400 or a
  hand-off's 500 failed a file for good that lands with its length. A 408 or a cut during a pause is the pause's (§
  "Pause"). The `OPTIONS` is there because a server that refuses early and closes can lose its own 411 to the reset;
  read as a lost connection, the outage wait would reconnect and send the same body until it gave up. A server that
  doesn't answer it, or that's gone by the time its stored length is asked for, is the lost connection it looks like.
- **On a Nextcloud, a refused `MKCOL` or assembling `MOVE` counts the same way** (`refused_upload`). ❗ The `MOVE` is
  where one on S3 says that a hand-off lost its chunks' bodies, when it listed no length for the first one: it answers
  2xx to each empty chunk, then 500, since S3 won't put parts under 5 MB together (`EntityTooSmall`; a single one
  assembles empty, which the stored length gives away). Chunks without a length that do arrive are stored whole there
  (`nextcloud:35.0.3-apache`, Redis, chunking v2, VersityGW, by `curl` and the two `nextcloud_test.rs` cells with 6 MiB
  chunks, 2026-12-22). The `MKCOL` is there for a file under one chunk: with its length it goes as one plain `PUT`,
  which needs none.
- **What's held against the SERVER is less** (`UnknownLengths`, one count of strikes): once settled,
  `supports_unknown_length_writes` answers `false` until the next connect, so every such file is measured first, a whole
  extra decode each. Only what a healthy server can't do settles it alone: a 411, a 501, an early 2xx, a stored length
  that's off. The rest are one strike each, and two settle it, unless an upload of unknown length landed whole in
  between: a kept-alive connection closed just as the upload took it, a busy server's 503, or a listing that didn't come
  would otherwise cost a healthy server every later file's extra decode.
- **What it costs**: every such file already on its way when it settles is sent twice, up to one per parallel copy, plus
  the one before them when it takes two strikes. An upload past the engine's question that finds it settled is refused
  with the same error before a byte goes out, unless it's small.
- **Compress still spools** (`crates/cmdr-operations/src/archive_edit/fresh_compress.rs`'s `direct` list names its
  backends): an upload that has to run again would have to compress everything again.
- Pinned by `read_ahead_test.rs` (small sources, the limit, a failure and a cancel before any request) and, with the
  read-ahead off, `unknown_length_test.rs` against `fake_dav.rs` (each way to be wrong, every status on its side of the
  line, the strikes, the failing source, the cancels, the reconnect, the small Nextcloud), and against real servers by
  `integration_test.rs::{an_upload_of_unknown_length_lands_byte_exact, a_source_of_unknown_length_that_fails_partway_lands_nothing}`,
  `nextcloud_test.rs::{a_source_of_unknown_length_goes_up_in_chunks_to_its_end, a_source_of_unknown_length_that_is_empty_or_damaged_ends_honestly}`,
  and the app's `webdav_wire_cost_test.rs` and `webdav_pause_test.rs`.

## Pause

The engine pauses a copy by parking the SOURCE between pieces (`CheckpointStream`), which leaves this backend's `PUT`
body silent mid-request, and every server drops a silent body sooner or later: nginx's `client_body_timeout` and
Apache's `Timeout` after about a minute. Apache answers `408 Request Timeout` while the body is still parked, then
closes (verified on httpd 2.4.69, `webdav-fixture-impatient` with a 3 s limit, by a raw socket and the cell below,
2026-10-20). Before this, that 408 failed the file as an `IoError` in the middle of the pause (GitHub #358).

**Decision: let the server cut it, then re-run the FILE once the pause lifts, ❌ not S3's set-aside-and-resend.** S3 can
resend because it buffers a part before sending it (`crates/cmdr-s3/DETAILS.md` § "Pause"); this upload streams the
source straight into the body, and the source can't be read twice from inside a write. So `writes.rs`:

- The body notes when the operation was paused as it asked the source for a piece (`ScanStop::is_stopping_or_paused`,
  off the source's `stop_signal`), which is exactly where the engine's pause parks it.
- A `PUT` that then ends in a 408 or a cut connection is `PutFailure::CutByPause`: the caller removes what the upload
  left (the temp, or a chunked upload's collection) at once, the write waits for the pause to lift, and answers
  `PauseOutlasted`. That's a transport fault the person's pause caused, so the engine's per-file retry runs the file
  again from its first byte WITHOUT spending an attempt (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Retrying
  one FILE"), on a temp of its own: any number of long pauses can't fail the file (GitHub #621). It's ❌ not
  `ConnectionTimeout`, which the engine waits on, and ❌ not `DeviceDisconnected`, which would drop a healthy client.
- ❗ **The wait comes before the answer**: answering at once would have the retry start its new `PUT` straight into the
  pause, for the server to cut off again. A cancel during the wait is `Cancelled`.
- **A download needs none of this**: a paused one leaves the GET's body unread until the server drops it, the next read
  says so as a cut body (§ "The error table"), and the engine, which knows about the pause, turns that into
  `PauseOutlasted` (`crates/cmdr-operations/src/transfer/checkpoint_stream.rs`). Pinned by
  `crates/cmdr-operations/tests/backend_suites/webdav_cut_download_test.rs`, without Docker.
- **A server that waits out the pause costs nothing**: the body carries on where it stopped. Only an outlasted server
  costs the bytes already sent, once per outlasted pause. The silence watch (§ "Silent or slow") keeps asking `OPTIONS`
  every 10 s while a paused upload waits, as it does for any waiting operation.
- Pinned by `crates/cmdr-operations/tests/backend_suites/webdav_pause_test.rs`: a pause past the fixture's patience
  resumes and lands byte-exact with no temp left, and a cancel during that wait leaves nothing.

## Chunked uploads (Nextcloud)

**Why**: a reverse proxy in front of a Nextcloud commonly caps one request's body (Cloudflare at 100 MB on its Free and
Pro plans, an nginx at its `client_max_body_size`), so a big file sent as ONE `PUT` fails after the user waited through
most of it (issue #174). Nextcloud's answer is its chunking API (developer manual, "Chunked file upload"), and this
backend uses it for every file bigger than one chunk, and for every file of unknown length that isn't small:

1. `MKCOL <install>/remote.php/dav/uploads/<user id>/cmdr-<uuid>/`.
2. `PUT` chunks `00001`, `00002`, … into it, each one of `writes.rs`'s streaming `PUT`s (`stream_put`) over a window of
   the one source stream (`chunked_upload.rs`'s `SharedSource`), so the size guard, the read-ahead, progress, and cancel
   hold per chunk exactly as for a whole file.
3. `MOVE …/cmdr-<uuid>/.file` onto the target, which assembles the chunks; the server then drops the collection itself.

- **v2, with v1 for free.** All three carry `Destination` (the target, as the `dav/files` endpoint spells it), which v2
  requires, and the chunks carry `OC-Total-Length` so v2 checks the quota on the first chunk (507) rather than at the
  `MOVE`. v2 runs only where the server has a distributed cache (Redis or Memcached); without one its plugin steps aside
  and the same requests assemble the v1 way (read in `apps/dav/lib/Upload/ChunkingV2Plugin.php`, Nextcloud 35.0.0,
  2026-10-14). The fixture has none, so its cell runs v1; the request shape is v2's.
- **Detection: `X-User-Id` on the connect probe's 207**, plus a base URL on one of Nextcloud's account endpoints
  (`remote.php/webdav/…` or `remote.php/dav/files/<user>/…`). Nextcloud's `UserIdHeaderPlugin` sets it on every
  authenticated DAV answer (verified on `nextcloud:35.0.0-apache` by `curl`, both endpoints, 2026-10-14); it's also the
  only reliable source of the USER ID the uploads home is filed under, which can differ from the login name (an email
  login, LDAP). Zero extra requests. ❌ Not `d:current-user-principal`: the legacy `remote.php/webdav/` answers it 404.
  No `OC-*` header appears on a plain DAV answer, and `status.php` would be a request per connect. A public share, the
  DAV root, and every non-Nextcloud server upload in one piece. The answer lives on the `WebdavClient`, so each
  reconnect asks again.
- ❗ **The `Destination` must be on `remote.php/dav`.** sabre/dav resolves it against its own base, so a target on the
  legacy `remote.php/webdav/` is re-spelled as `remote.php/dav/files/<user id>/…` (`chunking.rs`).
- **Chunk size and threshold are one number, 64 MiB** (`CHUNK_SIZE`): under Cloudflare's cap, far above v2's 5 MB floor
  for every chunk but the last, and a file that fits in one chunk keeps the single `PUT`. A file needing more than v2's
  10,000 chunks (625 GiB) gets longer ones. Names are zero-padded to five digits so v1's name order is the number order.
- **A source of unknown length goes up chunk after chunk until it ends**, unless it ends within the first MiB (§ "An
  upload of unknown length"), so a proxy's cap can't stop one that turns out big. Its chunks are `PUT`s without a length
  and nothing carries `OC-Total-Length`, which leaves a full quota to show partway instead of up front. Whether there's
  more is asked BETWEEN chunks, with no request open (`SharedSource::has_more`): a source that ends on a chunk's
  boundary sends no empty chunk, and a pause there silences nobody's body. An empty source has no chunk to assemble,
  which the read-ahead finds out before it gets here. Past 10,000 chunks (625 GiB) it needs longer ones, which takes the
  length: that's `LengthRequired` for this file, ❌ without holding it against the server. The assembled file's length
  is what gets confirmed, so a chunk a proxy shortened is caught there.
- ❗ **The first chunk of such an upload is looked at as soon as it's up** (`confirm_first_chunk`), once the source
  shows that a second one follows. A hand-off that loses the contents of a body without a length answers 2xx to each
  chunk, so without the look the whole file goes up for nothing before the end shows it. Another length than was sent
  drops the collection there and answers `LengthRequired`, as the look at the end does; the waste is one chunk. **No
  length to read isn't a verdict** (a refusal, a lost connection, a listing without one): the upload carries on, and the
  look at the assembled file decides, which stays in any case for a later chunk cut short. It costs one request per file
  of unknown length that needs a second chunk, and none for any other.
  - **The question is a `Depth: 1` PROPFIND on the upload's own collection**, reading the member whose name is the
    number 1. ❌ Not a `Depth: 0` on the chunk: without v2 the chunk is a file there and answers, but with v2 on S3 both
    `00001` and `1` are a 404, and only the listing has the part, as `1`. An emptied chunk lists as `0` on both. The
    listing also holds the server's own `.file` (and `.target` with v2), which aren't numbers. (Verified on
    `nextcloud:35.0.3-apache`, by `curl` and `nextcloud_test.rs::the_first_chunks_stored_length_can_be_asked_for`: the
    fixture, without v2, and one with Redis 7 and VersityGW 1.12.0 behind it, 2026-12-23.)
- **Dates ride the assembling `MOVE`** (`X-OC-Mtime`, `X-OC-CTime`), which answers `accepted` for each like a `PUT` does
  (same server, by `curl` and the cell).
- **The target sees nothing until the `MOVE`.** Any failure before it (a refused chunk, a cancel, a source of the wrong
  length) DELETEs the collection, which also cancels a v2 backend write, and leaves the target alone; a failed `MOVE`
  removes the target too. The server expires an abandoned collection after a day anyway. ❗ A cancel's DELETE can land
  while the server still reads the cut-off chunk, and Nextcloud refuses it (403) for as long as that chunk holds the
  collection's lock (2 in 25 cancels on `nextcloud:35.0.0-apache` under load, read from its access log, 2026-10-29). So
  one DELETE goes inline and a refused one is retried in the background after 0.25, 0.5, 1, and 2 s
  (`chunked_upload.rs`'s `retry_abandon`): the cancel answers at once, and the chunks don't sit on the user's server for
  a day. A source that runs dry is reported as the whole file's short count; one with bytes left after the last chunk is
  refused before the `MOVE`.
- **The `MOVE` budget grows with the file**: assembly copies every chunk, so past `MUTATION_BUDGET` it allows 10 MiB/s.
- **Pause** parks in the source stream as it does for a single `PUT` (mid-chunk); each window forwards the source's
  `stop_signal`, so a chunk the server cuts off during a pause takes the same way out (§ "Pause"), the whole upload
  abandoned and sent again. A pause over a day loses the upload anyway: the server expires it.
- Pinned by `chunking_test.rs` (detection, URLs, the plan), `src/volume/chunked_upload_test.rs` (the windows), and
  `nextcloud_test.rs::a_big_file_goes_up_in_chunks_and_a_cancelled_one_leaves_nothing` (byte-exact, dates, progress,
  collections gone after success and after a cancel; it shrinks chunks to 5 MiB). Nextcloud refuses to LIST the uploads
  home, so the cell asks for each collection by the name `chunked_upload::STARTED` recorded. The look at the first
  chunk: `unknown_length_test.rs`.

## What a real server answers

The things this backend's shape rests on here are the SERVER's behaviour, not ours, and a stock Apache `mod_dav` can
settle none of them: it honours `Range` natively and omits the quota properties entirely. `volume/nextcloud_test.rs`
pins each one against `webdav-fixture-nextcloud`, and `desktop-rust-webdav-nextcloud` is the lane that runs it. Read the
numbers here as one server's answer, evidence-anchored, rather than as the protocol's.

- **A ranged GET comes back 206 with exactly the window asked for** (verified on `nextcloud:34.0.2-apache`, sabre/dav
  behind Apache 2.4.68 + PHP 8.5.9, by the Docker cell, 2026-09-02). The 200 path in `streams.rs` stays anyway: RFC 9110
  § 14.2 makes ranges optional, no other real server has been watched, and the fallback costs a whole file's bandwidth
  only when it fires. What exercises it is a fixture built to: `webdav-fixture-norange` serves the same export under
  Apache's `MaxRanges none`, which answers every ranged GET 200 with `Accept-Ranges: none` and the whole file (verified
  on httpd 2.4.68 by `curl` and by the two cells, 2026-09-02). Both halves of the skip are pinned there — the resumed
  stream and `read_range` — and each cell asks the server what it answered before asserting on the backend, so a fixture
  that started honouring `Range` fails rather than quietly re-testing the 206 path.
- ❗ **A GET's length is the server's or the caller's, ❌ never a guessed `0`** (`streams.rs`). An answer with no
  `Content-Length` (a proxy that stripped it, a chunked body) declares the caller's hint (`open_read_stream_with_hint`),
  else `Unknown`; a body that ends before the length the server named (a 206's `Content-Range`) fails with an `IoError`
  instead of ending cleanly. Before this, a lengthless `200` declared exactly zero bytes, so a WebDAV destination always
  refused it and an MTP one was told to expect an empty object (#538). Pinned by `get_length_test.rs` against
  `src/volume/fake_dav.rs`, the in-process server `slow_server_test.rs` shares.
- **A PUT with no `Content-Length` is accepted, 201 Created, body byte-exact**, by all four servers asked: httpd 2.4
  `mod_dav`, nginx 1.29 `ngx_http_dav_module`, rclone `serve webdav`, and `nextcloud:35-apache` (200 MiB and an empty
  body, `curl` over HTTP/1.1 against each in Docker, 2026-12-21; the crate's cells hold Apache and Nextcloud to it). So
  a source of unknown length goes up as it is (§ "An upload of unknown length"). ❗ Four servers aren't every proxy: no
  NAS has been asked, and none of the four stood behind a proxy or a FastCGI hand-off that rewrites a chunked body,
  which is why the 201 is checked.
- ❗ **A connection cut mid-body leaves a prefix on two of the four**: Apache and nginx keep nothing, rclone and
  Nextcloud keep what had arrived (Nextcloud checks a promised length only when there is one). Same servers, method, and
  date. It's why every failed upload DELETEs its target.
- **Nextcloud's chunked upload takes chunks without a length and no `OC-Total-Length`**: the assembling `MOVE` answers a
  byte-exact file and accepts `X-OC-Mtime` (same date, by `curl` and the cell).
- ❗ **A link on the server is never told as one, and servers differ in what they make of it** (read in their sources,
  2026-12-26, not run): `mod_dav_fs` leaves a link out of the listing without a word (`dav_fs_walker` takes regular
  files and folders, by `lstat`); nginx's `ngx_http_dav_ext_module` (`ngx_de_info` is a `stat`) and sabre/dav's own file
  tree (`is_dir`) follow it, so it lists as a plain folder. There, a delete of the folder walks in and removes what the
  link leads to, wherever that is, and nothing in the protocol lets us see it coming: hence `tells_links_apart` `false`
  and `RealPath::CantSay`.
- **RFC 4331 quota reports the ACCOUNT's numbers.** A 5 GiB account answers `quota-available-bytes` + `quota-used-bytes`
  adding up to exactly 5,368,709,120, nothing like the container's disk (same server and date). `get_space_info` reads
  that pair as `SpaceInfo::Bounded`, and ❗ the used figure there is `quota-used-bytes` and ❌ never `oc:size`, so the
  three numbers stay one self-consistent set.
- **An account with NO quota answers `quota-used-bytes: 0`, however much it holds.** This is the trap, and it's the
  common case: unlimited is what a stock Nextcloud user gets. Alongside it comes `quota-available-bytes: -3`, the
  `SPACE_UNLIMITED` sentinel (`-1` and `-2` are the others). Measured on the fixture's own Nextcloud (2026-09-03): the
  two accounts hold the identical ~65 MB skeleton, and the quota'd one reports `quota-used-bytes: 64934262` while the
  unlimited one reports `0`. It isn't a stale filecache — `occ files:scan` finds 0 new and 0 updated and the figure
  stays 0. ❌ So "the used figure is real whenever the ceiling isn't" is FALSE, and trusting it renders "0 bytes used"
  under the pane of an account full of files.
- **`oc:size` is the way out, and the reason a non-standard property is in `PROPFIND_BODY`.** ownCloud's namespace
  (`http://owncloud.org/ns`), inherited by Nextcloud, carries the bytes a collection holds counting everything under it,
  and on the account root that IS the used figure: `64934262` on both fixture accounts, matching `quota-used-bytes`
  exactly wherever that one works. `get_space_info` prefers it in the unbounded branch and falls back to
  `quota-used-bytes`, so Apache `mod_dav` and generic sabre/dav are untouched (they send neither, and land on
  `NotSupported`). The parser resolves it by NAMESPACE, never by the `oc:` prefix a document happens to use, since a
  server may bind ownCloud's namespace to any prefix and `oc` to anything else; `propfind_test.rs` pins that with a
  decoy. ❗ The bar for the next vendor property: the standard has to be unable to answer the question at all, the
  fallback has to leave every other server exactly as it was, and a fixture cell has to hold the claim up.
- ❗ The `occ` quota is applied at process start, so a quota changed on a live server stays invisible over WebDAV until
  the server restarts; the fixture provisions in a `before-starting` hook (before apache binds) for exactly that reason.

What the pane does with each shape: `cmdr-fs`'s `SpaceInfo`, and `apps/desktop/src/lib/file-explorer/DETAILS.md`.

## Dates

Copies off this backend always keep the source's modification date; copies onto it keep it only where the SERVER can
store one. The cross-backend contract is `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the
source's metadata".

- **Source**: the read stream reports the GET's `Last-Modified`, the same date a PROPFIND lists as `getlastmodified`
  (whole seconds), so it costs no round trip. Both Apache and Nextcloud send it on 200 and 206 alike.
- **Destination, best effort**: the PUT carries `X-OC-Mtime: <Unix seconds>` when the source has a date. ownCloud's
  extension, honored by Nextcloud (it answers `X-OC-MTime: accepted`), ownCloud, and rclone. WebDAV itself has no way to
  set a date: `getlastmodified` is a protected live property that no PROPPATCH may change. A server without the
  extension ignores the header and keeps its own date; that's a `debug!`, never a failure. The staging `MOVE` keeps what
  the PUT set (verified on `nextcloud:35.0.0-apache` by `nextcloud_a_copy_keeps_the_source_date`, 2026-10-12).
- ❗ **Apache `mod_dav` stores no date at all** (verified on httpd 2.4, by `conformance_test.rs`, 2026-10-07), so its
  cells split the contract: the source half runs on `seed.sh`'s `dated.txt` (the fixture's own `touch -d`, the only way
  to age a file there), and `apache_stores_no_date_so_a_copy_onto_it_carries_its_own` asserts the limit so it stays a
  fact. The destination half is pinned where it can hold, `nextcloud_test.rs`, so a PUT that stops sending the header
  fails a cell. For the mtime that's a per-fixture expectation, ❌ not a capability flag: mtime isn't a loss-note class,
  so nothing in the app branches on it. Creation and folder dates ARE a capability (§ "Creation dates and folder
  dates"), because the loss note reads it.
- **Through the engine**, only the copy-off cell exists
  (`webdav_integration_a_copy_off_a_server_keeps_the_source_date`): the shared lane's servers are all Apache, and the
  Nextcloud lane runs this crate's cells only.

### Creation dates and folder dates (Nextcloud)

WebDAV has no standard way to set either; Nextcloud has its own, documented in its WebDAV client API ("Basic File &
Folder Operations": the `X-OC-CTime` request header and the `nc:creation_time` property). Verified on
`nextcloud:34.0.2-apache` (`webdav-fixture-nextcloud`, by `curl` and the cells below, 2026-10-12):

- **A file's creation date rides the PUT** as `X-OC-CTime: <Unix seconds>` beside `X-OC-Mtime`; the server answers
  `X-OC-CTime: accepted`, lists it as `creationdate` and `nc:creation_time`, and the staging `MOVE` keeps it. Zero new
  requests. A server that took the probe's word and then didn't take the header is a `warn!` (the loss note can't hear a
  refusal inside `write_from_stream`).
- **A folder's creation and modification dates take ONE PROPPATCH** (`d:lastmodified` and `nc:creation_time`, whole
  seconds) in `apply_metadata`, after its contents land: one request per created folder, like SFTP's and SMB's
  `SETSTAT`. A 207 whose every `propstat` is 2xx is `Kept`; anything else `Refused`.
- ❗ **Which server keeps them is the connect probe's answer**, per volume: the probe alone asks for `nc:creation_time`
  (`transport.rs`'s `PROBE_BODY`), and a 2xx `propstat` holding it sets `keeps_dates`, re-read on every reconnect.
  `metadata_caps()` then answers `WebdavVolume::DATE_KEEPING_CAPS` (stores `CREATED`, folders keep `CREATED` and their
  modification date), else `MetadataCaps::NONE`. ❌ Not every PROPFIND: on a server without it every entry grows a 404
  `propstat`, real bytes on a big listing. ❌ Never PROPPATCH dates on `mod_dav`: it answers 207 and stores them as dead
  properties, changing nothing, so the copy would report dates kept that weren't. Pinned by
  `conformance_test.rs::apache_keeps_no_creation_dates_and_says_so`.
- **Copies off the server report no creation date**: a GET carries none, and a PROPFIND per file would be a request per
  file. A folder's comes off the listing, like every backend's.
- ❗ **Nextcloud answers `creationdate` 1970-01-01 for an item with no creation time** (anything not uploaded with
  `X-OC-CTime`, every folder it made itself). The parser reads that as none: as a date, a copy off the server would
  stamp 1970 on the user's folder (`FolderMetadata` carries a listed creation date onto every created folder).
- **Pinned by**
  `nextcloud_test.rs::{nextcloud_keeps_a_files_creation_date, nextcloud_keeps_a_folders_dates, a_folder_with_no_creation_time_lists_none}`
  and `propfind_test.rs` (the epoch, the namespace, the PROPPATCH answer).

## The reconnect model

The lifecycle is `cmdr_fs::volume::http_session`, shared with `cmdr-s3`: `crates/cmdr-fs/DETAILS.md` § "The HTTP
backends' connection lifecycle" has the mechanism and its reasoning (the drop on the first `DeviceDisconnected`, the
backoff, the one unattended try, and why a failing request loses only the client it went out on). `reconnect.rs` brings
what is this backend's own: the PROPFIND probe, and its refusals mapped (`AuthenticationRejected` and
`AuthMethodUnsupported` spend the unattended try; `NeedsCredentials` asks a person without spending it).
`attempt_reconnect` probes now; `reconnect_with_credentials(SignIn)` requires the volume's own username (another account
is another volume: `NotSupported`), then signs in through the shared lifecycle, which files the secret only once it
connected (#530). `UnattendedReconnect` is `SwitchOff`, `NoStoredSecret`, or `Possible`. `sign_in_prompt` is always
`SignInShape::Password`, so the sheet renders one field under a read-only username.

## Bounded bodies

A hostile or broken server can stream an answer forever, so every buffered body reads through `WebdavClient::read_body`
with a cap, ❌ never `.text()` / `.bytes()`. An announced `Content-Length` past the cap is refused before a byte is
read; a streamed overrun stops at the cap. `MAX_LISTING_BODY` (128 MiB, about 200,000 children at 500–700 bytes each)
bounds a PROPFIND; `MAX_PROBE_BODY` (1 MiB) bounds the connect probe's `Depth: 0`. A listing past its cap is a typed
`PropfindOutcome::TooLarge`, which `volume/query.rs` answers as an `IoError`. So is one the server says it cut short
itself (a `response` with a `507` of its own, RFC 6578's form): what it left out would read as missing, and
`listings_end_early` answers `false` on the strength of it (`query_test.rs`). ❗ And so is one whose `multistatus` never
closes (`propfind::Unreadable::CutOff`, an `AnswerCutOff`): an answer that names no length, as an HTTP/1.0 proxy's, ends
with its connection, so the transport can't tell a cut from the end, and `quick-xml` doesn't mind an open element at the
end of its input. Streaming reads and writes (GET, PUT) are never buffered, so they carry no cap.

What fits under the cap still reaches `propfind.rs`, so the parser is fuzzed: the `fuzzing` feature exposes
`fuzzing::propfind`, which the `webdav_propfind` target drives, beside `fuzzing::challenge` for `WWW-Authenticate`
(`webdav_challenge`; `fuzz/DETAILS.md`).

## Silent or slow

A server that goes SILENT (a NAS asleep, Wi-Fi gone, a VPN dropped) closes nothing, and HTTP has no keepalive, so a
request on one waits for its budget and ends with `ConnectionTimeout`, which says nothing about the server. ❌ A timeout
can't be the signal: a huge listing on a slow NAS times out just the same, and reading one as a lost connection would
flicker `Disconnected` on a server that's merely busy. So `cmdr_fs::volume::liveness` (shared with `cmdr-s3`) watches
for silence instead:

- **What counts as hearing from the server**: a response's headers (`WebdavClient::send`, which every request goes out
  through), each body chunk (PROPFIND bodies are read chunk by chunk for this; `WebdavReadStream` notes its own), and
  each upload piece hyper takes. The last is sound because hyper asks for the next piece only as the socket drains, and
  a socket drains only while the far end acknowledges; without it, a server that says nothing until the whole upload is
  in would look silent for its entire length.
- **The ladder** (`Timings::PRODUCTION`): with an operation waiting (`noting` holds a `Waiting`) and 10 s of quiet, the
  watch sends an `OPTIONS` on the base URL through a pool-free client, so it always dials FRESH: a pooled probe could
  ride the very connection that went quiet. ANY answer (a 401, a 405) means busy, and the wait goes on. Two unanswered
  in a row, 10 s budget each, means gone: 30 s in all, the silence `cmdr-smb` and `cmdr-sftp` allow. A byte on any
  request while a probe is out counts as its answer.
- **Gone** cancels the client's `lost` token. `noting` races every operation against it and answers
  `DeviceDisconnected`, which takes the refused path from there: one `Disconnected`, the backoff if the switch is on,
  nothing if it's off.
- **Cost**: nothing while idle (the clock starts when the first operation starts waiting, and the watch ends with the
  last), no probe while bytes flow, and one small request per 10 s of silence otherwise.

What stays deliberately out of reach: a server alive enough to answer a fresh `OPTIONS` while one request's connection
has died is slow, not gone, to this watch, and that request waits for its own budget. The OS covers the idle half of
that: `reqwest` keeps TCP keepalive on pooled connections (15 s idle, 3 probes 15 s apart; verified on reqwest 0.13.4,
`ClientBuilder::new`, 2026-09-23), so a dead idle connection is reaped rather than handed to the next request. A
single-threaded server too busy to answer anything for 30 s would read as gone; no NAS or Nextcloud setup works that
way.

Pinned three ways: `crates/cmdr-fs/src/volume/liveness_test.rs` runs the ladder on a paused clock with a closure for a
probe (exact deadlines, no server); `volume/slow_server_test.rs` runs it for real on a shortened ladder against an
in-process server that holds a listing, trickles a body, or goes quiet on command; `volume/connection_drop_test.rs` runs
the production ladder against Apache behind a black-holed `TcpProxy`.

## Connecting from the frontend

The sign-in UI's command surface is protocol-agnostic: `connectServer` (a brand-new target) and `connectSavedPlace` (one
already saved) in `apps/desktop/src-tauri/src/commands/servers.rs`, documented end to end in
`apps/desktop/src/lib/servers/DETAILS.md`. Both funnel into `cmdr_network::webdav_volume_wiring::connect_and_register`,
which answers with outcomes (`ServerConnectOutcome`, widened across protocols)
`connected | authentication_rejected | needs_credentials | auth_method_unsupported | needs_certificate_approval | certificate_rejected | not_a_webdav_server | timed_out | unreachable | cancelled`
(`AuthMethodUnsupported` is its own variant, ❌ never folded into `AuthenticationRejected`: nothing about the password
is known to be wrong). The rest of the app's commands: `cancelServerConnect`, `disconnectPlace`,
`saveWebdavCredentials(url, username, secret)` / `hasServerSecret` / `forgetServerSecret`, `getKnownWebdavServers` /
`forgetServer` (the unsuffixed ones are the protocol-agnostic `servers.ts`). Editing a saved server without connecting
goes through the protocol-agnostic `updateSavedServer` (`commands/servers.rs`), which calls
`webdav_volume_wiring::save_without_connecting` directly. ❗ Neither that edit nor a connect can change `pinned`:
`webdav_known_servers::remember` honors it only for a NEW entry and carries the stored value across on a replace, so a
reconnect can't undo an unpin; it defaults to FALSE, and `getKnownWebdavServers` in `tauri-commands/webdav.ts` is the
one place that default is spelled. `getWebdavUnattendedReconnect(volumeId)`, and the backend-neutral
`reconnectSmbVolume` / `reconnectSmbVolumeWithCredentials` / `getVolumeSignInState`.

### `https` first, for a typed `http` address

Basic auth puts the password on every request, so over `http` it crosses the network readable wherever Digest can't
stand in for it (§ "Both offered"; #540; David's call, 2026-10-19: warn, and try `https` first). `connectServer` (a
typed address) dials through `WebdavConnectionParams::dial_preferring_https` (`https_first.rs`): when the address is
`http`, an unauthenticated `OPTIONS` to its `https_twin` (same host and path, an explicit port kept, the default one
moved to 443) decides. An answer carrying a `DAV` header (any status) over a TLS handshake this Mac trusts moves the
dial, so the server is saved, keyed, and identified by the `https` URL from the start. A plain-`http` port, an untrusted
certificate (the self-signed NAS), a refusal, 4 s of silence, and an answer without `DAV` all fall back to the typed
address, and the sheet's warning stays up for it (`apps/desktop/src/lib/servers/DETAILS.md`).

- ❗ **Only a `DAV` answer counts** (#540): a 443 serving another vhost, or a 301 back to `http`, answers `OPTIONS` too.
  A server that wants auth before it says `DAV` reads as "doesn't answer", which errs toward the typed address.
- ❗ **A twin whose DIAL fails falls back to the typed address**, whatever the reason but Cancel: the probe proves
  something speaks WebDAV there, ❌ not that it's the server typed (another root, another account). The caller hands in
  one dial closure that re-offers the secret under each address's own key.

- ❌ **Never `https`-first for a SAVED place** (`connect_and_register_since`): the saved URL is its volume id and its
  secret's key, so a silent move would orphan both.
- ❗ **The probe runs under the attempt's cancel token**, with both candidate places registered, so Cancel and a server
  move reach it like the dial.
- ❗ **No credentials on the probe.** It runs before the password has anywhere safe to go.

## A folder's DELETE

`DELETE` on a collection is recursive (RFC 4918 § 9.6.1), and so is a forced `MOVE` onto one (§ 9.9.3, the destination
is deleted first). The trait's verbs are one node (`Volume::delete`) and never a held folder (`Volume::rename`), so both
refuse with `ENOTEMPTY` when a `Depth: 1` PROPFIND counts anything under the target (`mutation.rs::refuse_if_held`).

That count alone leaves a window: a child landing between the PROPFIND and the recursive verb (one round trip, 20–150 ms
on Nextcloud) would go with the folder, and the call would report success. So a folder the count found empty is moved
aside first (`delete_aside.rs`), for a delete (the same-volume move's source sweep included, via `delete_directory`) and
for a forced rename onto it (`replace_collection`):

1. `MOVE` it to `<name>.cmdr-deleting-<uuid>` beside it (`Overwrite: F`). Nobody else knows that name, so nothing new
   can land in it; a writer aiming at the old path gets a 409 instead of losing a file.
2. Count it there (`Depth: 1`). Empty: `DELETE` it, which can no longer race. A 404 there counts as done. For a forced
   rename, the source first `MOVE`s onto the now-free name with `Overwrite: F` (never `T`, so nothing it replaces is
   unconfirmed), then the empty aside is deleted; a failure there leaves only what the next listing tidies.
3. Held, or the `DELETE` (or the rename's `MOVE` in) refused: `MOVE` it back (`Overwrite: F`) and answer `ENOTEMPTY` (or
   the refusal). When the original name was taken meanwhile, it goes to `<name> (kept by Cmdr)` (then `… 2`, up to 20)
   and the error says where; when even that fails, the error names the aside. Nothing is lost in any branch.
4. A server that refuses the first `MOVE` (403, 405, 501) gets the plain `DELETE` (or the plain `Overwrite: T` rename),
   with the window above still open there. A Nextcloud share's root is the case in mind; its `MOVE` renames the mount
   point, so it likely takes the main path (not verified on a share).

Why it holds up:

- **It runs on a task of its own.** Once the folder is aside, only finishing puts it right, so a caller that stops
  waiting (the silence watch's cut, a dropped future) doesn't strand it. Each request keeps its `MUTATION_BUDGET`.
- **The aside hides by ownership** (`StagingTemp::adopt`, `cmdr_fs::staging`), so a pane doesn't flash it while the
  delete holds it, and a leftover nobody holds shows under a name that still says which folder it was.
- **A crash between the steps leaves an EMPTY aside at worst**, and the next listing of its parent deletes it
  (`tidied_leftover`). Only an empty one with the strict name (`is_deleting_aside_name`), never one in flight here: a
  held leftover is a folder whose move back didn't happen. Another device's Cmdr mid-delete can lose that race to the
  tidy; its delete then reports the 404 of a folder that's gone, which is what it was doing anyway.
- **Files are still deleted one by one under their real names first**, so Nextcloud's trash only ever receives the empty
  aside, as `<name>.cmdr-deleting-<uuid>` (verified on Nextcloud 35.0.0 `webdav-fixture-nextcloud`, trashbin PROPFIND,
  2026-10-20).

Cells: `volume/delete_aside_test.rs` scripts the race on the fake server (`FakeDav::after`); its
`assert_delete_moves_aside_on_a_real_server` runs on Apache (`integration_test.rs`) and Nextcloud (`nextcloud_test.rs`).

Why not a protocol guard: neither closes the window on the fixture servers.

- **An `If` ETag precondition**: `mod_dav` gives a collection no `getetag` at all, and sabre/dav (Nextcloud) answers 412
  to ANY etag condition on a collection, its current one included, though the etag itself does change when a child lands
  (sabre validates etags on files only). So `If: (["<etag>"])` would fail every folder delete on Nextcloud.
- **A depth-infinity `LOCK`**: `mod_dav` enforces it (a foreign `PUT` into the folder is refused), but Nextcloud grants
  the lock and still takes the foreign `PUT` (201), then deletes it with the folder.

(verified on httpd 2.4.69 `webdav-fixture-apache` and Nextcloud 35.0.0 `webdav-fixture-nextcloud`, by hand with `curl`,
2026-10-20.)

A forced rename onto a FILE keeps the plain `Overwrite: T`: a file isn't recursive, so there's no window to close.

## Which side a test lives on

This crate: the parser, the path translation, the status table, the state machine and the silence ladder (no server),
the slow-server cells (`volume/slow_server_test.rs`, an in-process server, no Docker), and the Docker cells against the
fixture stack (`volume/integration_test.rs`, `volume/conformance_test.rs`, the "reconnect automatically" cells in
`volume/reconnect_test.rs`, and the real-drop cells in `volume/connection_drop_test.rs`, all `#[ignore]`d without it).
The drop cells cut the TCP connection in a `cmdr_fs::testing::tcp_proxy::TcpProxy` they own, refused and silent; ❌
never pause or stop a container for that, since the stack is shared by lease. The conformance cells answer with Apache's
own verbs, which is the point: `MOVE` overwrites by default, `DELETE` on a collection is recursive, and a `PROPFIND` of
a collection nobody has created yet is a 404 that the conflict scan owes an empty list for. The app: anything whose
other half is the transfer pipeline, the registry, or the listing cache, built on `volume::testing`.

The two size-mismatch cells sit here rather than in the app's transfer suite for a reason worth keeping: reaching that
guard through the real pipeline needs a local source that disagrees with its own stat, which only happens by racing a
truncation. A cell handing `write_from_stream` a `size` the source was never going to match asks the same question with
nothing to race.

`volume/nextcloud_test.rs` is the exception in two ways, both deliberate. Its server is heavy enough to stay out of the
shared fixture lane, so `desktop-rust-webdav-nextcloud` selects it by MODULE PATH (`test(volume::nextcloud_test::)`) and
the shared lane subtracts the same atom — renaming the module takes the cells out of both, and `WebdavNextcloudTestAtom`
is the one place to change with it. And two of its cells build a `reqwest` request directly rather than going through a
`Volume` method, because what they ask is what the server does with a request this backend never sends.

Every connection in `volume::testing` resolves through `fixture_target`, so `CMDR_WEBDAV_TEST_URL` (plus `_USERNAME`,
`_PASSWORD`, and an optional `_ROOT`) points the whole suite at a server of your own with no code change, under the
`own-server` nextest profile. All 26 selected cells pass that way against the fixture's own Nextcloud (2026-09-02),
conformance cells included. The cells that can only be honest against the seeded fixture say so and return; which ones,
and what the write cells do to a real account, is in `apps/desktop/test/webdav-servers/README.md`.

## Diagnostic privacy

WebDAV logs debug-escape operation paths and carry the HTTP status (`code=`) or typed transport kind. A transport
failure's `reqwest` prose goes whole into `detail=`; reports redact and cap it:
`apps/desktop/src-tauri/src/redact/DETAILS.md` § "External-text fields". The original error remains available to
classification and the typed `VolumeError` path.

## Not supported, and say so out loud

- NTLM, Negotiate (Kerberos), and the Digest forms § "Digest" lists (`AuthMethodUnsupported`). OAuth and app-password
  flows are plain passwords to this backend.
- WebDAV locks (LOCK/UNLOCK); a 423 is reported as busy. **Decision: deliberately not. Why:** locks guard against
  concurrent EDITORS, which Cmdr isn't: it copies, moves, and renames whole files, and the staged PUT+MOVE already keeps
  a partial off the user's filename. A lock adds server-side state that outlives a crash (a dead lock a person has to
  clear) for no operation Cmdr performs. Revisit only if a server refuses unlocked writes in practice.
- No watcher: `listing_watch_coverage` is `None`; `notify_mutation` is what keeps a pane honest.
- Quota (`get_space_info`) where the server reports a usable `quota-used-bytes`: with a non-negative
  `quota-available-bytes` beside it that's a bounded account, without one it's an unbounded reading (§ "What a real
  server answers"). Apache `mod_dav` sends neither property, so it gets `NotSupported`.

## The public surface is capped

Root re-exports: 5 items (`WebdavConnectionParams`, `WebdavConnectError`, `WebdavVolume`, `UnattendedReconnect`,
`connect_webdav_volume`) plus `pub mod volume`, which the check counts as a sixth root promise. Public modules: 1
(`volume`), plus `volume::testing` under the `testing` feature. Pub items in `volume`: 4 (`WebdavVolume`,
`UnattendedReconnect`, `ConnectionState`, `connect_webdav_volume`); the check's own `countSurface` measures 10, since it
counts the methods on `WebdavVolume` too. Two of those are editing a connected place (§ "The connection model"):
`sharing_connection` and `set_redial_root`, which fit none of the four dispositions for the reasons
`crates/cmdr-sftp/DETAILS.md` § "The public surface is capped" gives for their twins. `index-crate-isolation` is pinned
at exactly 6 / 1 / 10 (measured 2026-09-11, `pnpm check index-crate-isolation`): no slack, so the next widening is a
conversation rather than a drift. Certificate trust added none: the prompt is `cmdr_fs::volume::tls::CertificatePrompt`
riding a new `WebdavConnectError` variant, the pin arrives through a host seam, and the app writes it itself.
